#[cfg(test)]
mod tests;

use bytes::Bytes;

const MAX_DEPTH: usize = 32;
const MAX_VALUES: usize = 2_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Value {
    Nothing,
    Word(String),
    Text(Bytes),
    List(Vec<Self>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusKind {
    Ok,
    No,
    Bad,
    Bye,
    PreAuthenticated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) kind: StatusKind,
    pub(crate) code: Option<String>,
    pub(crate) text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Response {
    Continue,
    Untagged(Status),
    Tagged(String, Status),
    Data(Vec<Value>),
}

impl Value {
    pub(crate) fn word(&self) -> Option<&str> {
        match self {
            Self::Word(word) => Some(word),
            _ => None,
        }
    }

    pub(crate) fn text(&self) -> Option<String> {
        match self {
            Self::Word(word) => Some(word.clone()),
            Self::Text(text) => String::from_utf8(text.to_vec()).ok(),
            Self::Nothing | Self::List(_) => None,
        }
    }

    pub(crate) fn bytes(&self) -> Option<Bytes> {
        match self {
            Self::Text(text) => Some(text.clone()),
            Self::Word(word) => Some(Bytes::copy_from_slice(word.as_bytes())),
            Self::Nothing | Self::List(_) => None,
        }
    }

    pub(crate) fn number(&self) -> Option<u64> {
        self.word()?.parse().ok()
    }

    pub(crate) fn list(&self) -> &[Self] {
        match self {
            Self::List(values) => values,
            _ => &[],
        }
    }

    pub(crate) fn words(&self) -> Vec<String> {
        self.list().iter().filter_map(Self::word).map(str::to_owned).collect()
    }
}

impl Response {
    pub(crate) fn parse(response: &Bytes) -> Option<Self> {
        if response.starts_with(b"+") {
            return Some(Self::Continue);
        }

        let tag_end = response.iter().position(|byte| *byte == b' ')?;
        let tag = std::str::from_utf8(&response[..tag_end]).ok()?;
        let rest = response.slice(tag_end + 1..);
        let status = Status::parse(&rest);
        match (tag, status) {
            ("*", Some(status)) => Some(Self::Untagged(status)),
            ("*", None) => Some(Self::Data(values_of(&rest)?)),
            (tag, Some(status)) => Some(Self::Tagged(tag.to_owned(), status)),
            (_, None) => None,
        }
    }

    pub(crate) fn value_count(&self) -> usize {
        match self {
            Self::Data(values) => count_of(values),
            Self::Continue | Self::Untagged(_) | Self::Tagged(..) => 0,
        }
    }
}

impl StatusKind {
    fn named(name: &[u8]) -> Option<Self> {
        let kinds = [
            ("OK", Self::Ok),
            ("NO", Self::No),
            ("BAD", Self::Bad),
            ("BYE", Self::Bye),
            ("PREAUTH", Self::PreAuthenticated),
        ];
        kinds.into_iter().find(|(known, _)| name.eq_ignore_ascii_case(known.as_bytes())).map(|(_, kind)| kind)
    }
}

impl Status {
    fn parse(response: &[u8]) -> Option<Self> {
        let word_end = memchr::memchr(b' ', response).unwrap_or(response.len());
        let kind = StatusKind::named(&response[..word_end])?;
        let rest = String::from_utf8_lossy(response.get(word_end + 1..).unwrap_or_default());
        let coded = rest.strip_prefix('[').and_then(|rest| rest.split_once(']'));
        Some(match coded {
            Some((code, text)) => Self { kind, code: Some(code.to_owned()), text: text.trim().to_owned() },
            None => Self { kind, code: None, text: rest.trim().to_owned() },
        })
    }

    pub(crate) fn has_code(&self, name: &str) -> bool {
        let first = self.code.as_deref().and_then(|code| code.split(' ').next());
        first.is_some_and(|first| first.eq_ignore_ascii_case(name))
    }

    pub(crate) fn number_in(&self, name: &str) -> Option<u32> {
        let code = self.code.as_deref().filter(|_| self.has_code(name))?;
        code.split(' ').nth(1)?.parse().ok()
    }
}

pub(crate) fn literal_in(line: &[u8]) -> Option<(usize, u64)> {
    let start = line.strip_suffix(b"}")?.iter().rposition(|byte| *byte == b'{')?;
    let digits = std::str::from_utf8(&line[start + 1..line.len() - 1]).ok()?;
    Some((start, digits.strip_suffix('+').unwrap_or(digits).parse().ok()?))
}

fn count_of(values: &[Value]) -> usize {
    values.iter().map(|value| 1 + count_of(value.list())).sum()
}

fn values_of(response: &Bytes) -> Option<Vec<Value>> {
    let mut reader = Reader { source: response, position: 0, values_left: MAX_VALUES };
    reader.values(0)
}

struct Reader<'r> {
    source: &'r Bytes,
    position: usize,
    values_left: usize,
}

impl Reader<'_> {
    fn next_byte(&self) -> Option<u8> {
        self.source.get(self.position).copied()
    }

    fn values(&mut self, depth: usize) -> Option<Vec<Value>> {
        let mut values = Vec::new();
        loop {
            match self.next_byte() {
                None => return (depth == 0).then_some(values),
                Some(b' ') => self.position += 1,
                Some(b')') => {
                    self.position += 1;
                    return (depth > 0).then_some(values);
                }
                Some(first) => {
                    self.values_left = self.values_left.checked_sub(1)?;
                    values.push(self.value(first, depth)?);
                }
            }
        }
    }

    fn value(&mut self, first: u8, depth: usize) -> Option<Value> {
        match first {
            b'(' if depth < MAX_DEPTH => {
                self.position += 1;
                self.values(depth + 1).map(Value::List)
            }
            b'(' => None,
            b'"' => self.quoted(),
            b'{' => self.literal(),
            _ => self.word(),
        }
    }

    fn quoted(&mut self) -> Option<Value> {
        let mut text = Vec::new();
        self.position += 1;
        loop {
            let byte = self.next_byte()?;
            self.position += 1;
            match byte {
                b'"' => return Some(Value::Text(text.into())),
                b'\\' => {
                    text.push(self.next_byte()?);
                    self.position += 1;
                }
                _ => text.push(byte),
            }
        }
    }

    fn literal(&mut self) -> Option<Value> {
        let rest = &self.source[self.position..];
        let line_end = rest.iter().position(|byte| *byte == b'\r')?;
        let (_, size) = literal_in(&rest[..line_end])?;
        let start = self.position + line_end + 2;
        let end = start.checked_add(usize::try_from(size).ok()?)?;
        if end > self.source.len() {
            return None;
        }

        self.position = end;
        Some(Value::Text(self.source.slice(start..end)))
    }

    fn word(&mut self) -> Option<Value> {
        let rest = &self.source[self.position..];
        let mut open_brackets = 0_usize;
        let end = rest.iter().position(|byte| {
            match byte {
                b'[' => open_brackets += 1,
                b']' => open_brackets = open_brackets.saturating_sub(1),
                b' ' | b'(' | b')' | b'"' => return open_brackets == 0,
                _ => {}
            }
            false
        });
        let word = &rest[..end.unwrap_or(rest.len())];
        if word.is_empty() {
            return None;
        }

        self.position += word.len();
        let word = String::from_utf8_lossy(word).into_owned();
        Some(if word.eq_ignore_ascii_case("NIL") { Value::Nothing } else { Value::Word(word) })
    }
}
