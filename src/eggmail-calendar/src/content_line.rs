use std::fmt::Write as _;

use crate::CalendarError;

const LONGEST_LINE_BYTES: usize = 75;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub name: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentLine {
    pub group: Option<String>,
    pub name: String,
    pub parameters: Vec<Parameter>,
    pub value: String,
}

impl ContentLine {
    pub fn new(name: &str, value: impl Into<String>) -> Self {
        Self { group: None, name: name.to_owned(), parameters: Vec::new(), value: value.into() }
    }

    #[must_use]
    pub fn with(mut self, name: &str, value: impl Into<String>) -> Self {
        self.parameters.push(Parameter { name: name.to_owned(), values: vec![value.into()] });
        self
    }

    pub fn parse(line: &str) -> Result<Self, CalendarError> {
        let mut rest = line;
        let name_end = rest.find([';', ':']).ok_or(CalendarError::MalformedLine)?;
        let (full_name, after) = rest.split_at(name_end);
        let (group, name) = match full_name.rsplit_once('.') {
            Some((group, name)) => (Some(group.to_owned()), name),
            None => (None, full_name),
        };
        if !is_name(name) {
            return Err(CalendarError::MalformedLine);
        }

        rest = after;
        let mut parameters = Vec::new();
        while let Some(after) = rest.strip_prefix(';') {
            let (parameter, left) = read_parameter(after)?;
            parameters.push(parameter);
            rest = left;
        }

        let value = rest.strip_prefix(':').ok_or(CalendarError::MalformedLine)?.to_owned();
        Ok(Self { group, name: name.to_ascii_uppercase(), parameters, value })
    }

    pub fn parameter(&self, name: &str) -> Option<&str> {
        self.values_of(name).next()
    }

    pub fn values_of(&self, name: &str) -> impl Iterator<Item = &str> {
        let named = self.parameters.iter().filter(move |parameter| parameter.name.eq_ignore_ascii_case(name));
        named.flat_map(|parameter| parameter.values.iter().map(String::as_str))
    }

    pub fn set_parameter(&mut self, name: &str, value: Option<&str>) {
        self.parameters.retain(|parameter| !parameter.name.eq_ignore_ascii_case(name));
        if let Some(value) = value {
            self.parameters.push(Parameter { name: name.to_owned(), values: vec![value.to_owned()] });
        }
    }

    pub(crate) fn write(&self, output: &mut String) {
        let mut line = String::with_capacity(self.name.len() + self.value.len() + 16);
        if let Some(group) = &self.group {
            let _ = write!(line, "{group}.");
        }

        line.push_str(&self.name);
        for parameter in &self.parameters {
            let _ = write!(line, ";{}=", parameter.name);
            let values: Vec<String> = parameter.values.iter().map(|value| written_value(value)).collect();
            line.push_str(&values.join(","));
        }

        line.push(':');
        line.extend(self.value.chars().filter(|character| !matches!(character, '\r' | '\n')));
        fold(&line, output);
    }
}

pub(crate) fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)) {
        match (line.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => lines.push(line.to_owned()),
        }
    }

    lines.retain(|line| !line.trim().is_empty());
    lines
}

fn fold(line: &str, output: &mut String) {
    let mut used = 0;
    for character in line.chars() {
        let length = character.len_utf8();
        if used + length > LONGEST_LINE_BYTES {
            output.push_str("\r\n ");
            used = 1;
        }

        output.push(character);
        used += length;
    }

    output.push_str("\r\n");
}

fn read_parameter(text: &str) -> Result<(Parameter, &str), CalendarError> {
    let end = text.find(['=', ';', ':']).ok_or(CalendarError::MalformedLine)?;
    let (name, mut rest) = text.split_at(end);
    if !is_name(name) {
        return Err(CalendarError::MalformedLine);
    }

    let mut values = Vec::new();
    if !rest.starts_with('=') {
        values.push(name.to_owned());
        return Ok((Parameter { name: "TYPE".to_owned(), values }, rest));
    }

    while let Some(after) = rest.strip_prefix(['=', ',']) {
        let (value, left) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').ok_or(CalendarError::MalformedLine)?,
            None => after.split_at(after.find([',', ';', ':']).ok_or(CalendarError::MalformedLine)?),
        };
        values.push(read_value(value));
        rest = left;
    }

    Ok((Parameter { name: name.to_ascii_uppercase(), values }, rest))
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn read_value(value: &str) -> String {
    if !value.contains('^') {
        return value.to_owned();
    }

    let mut read = String::with_capacity(value.len());
    let mut characters = value.chars().peekable();
    while let Some(character) = characters.next() {
        let escaped = if character == '^' { characters.peek().copied() } else { None };
        match escaped {
            Some('n') => read.push('\n'),
            Some('^') => read.push('^'),
            Some('\'') => read.push('"'),
            _ => {
                read.push(character);
                continue;
            }
        }

        characters.next();
    }

    read
}

fn written_value(value: &str) -> String {
    let mut written = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '^' => written.push_str("^^"),
            '\n' => written.push_str("^n"),
            '"' => written.push_str("^'"),
            character if character.is_control() => {}
            character => written.push(character),
        }
    }

    if written.contains([',', ';', ':']) { format!("\"{written}\"") } else { written }
}
