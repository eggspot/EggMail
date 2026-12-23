use std::borrow::Cow;

use crate::error::{HeaderInjection, MimeError};
use crate::folding::{fold, validate_name};
use crate::header_list::{Field, is_blank};
use crate::header_names;

pub struct MessageHeaderEditor<'a> {
    message: &'a [u8],
    prepended: Vec<Cow<'a, [u8]>>,
    appended: Vec<Cow<'a, [u8]>>,
    rules: Vec<Rule>,
}

struct Rule {
    name: String,
    replacement: Option<Vec<u8>>,
}

impl<'a> MessageHeaderEditor<'a> {
    pub fn new(message: &'a [u8]) -> Self {
        Self { message, prepended: Vec::new(), appended: Vec::new(), rules: Vec::new() }
    }

    pub fn prepend(&mut self, name: &str, value: &str, allow_utf8: bool) -> Result<&mut Self, MimeError> {
        let field = fold(name, value, allow_utf8)?;
        self.prepended.push(Cow::Owned(field.into_bytes()));
        Ok(self)
    }

    pub fn prepend_raw(&mut self, field: impl Into<Cow<'a, [u8]>>) -> Result<&mut Self, HeaderInjection> {
        self.prepended.push(validated_raw_field(field.into())?);
        Ok(self)
    }

    pub fn append(&mut self, name: &str, value: &str, allow_utf8: bool) -> Result<&mut Self, MimeError> {
        let field = fold(name, value, allow_utf8)?;
        self.appended.push(Cow::Owned(field.into_bytes()));
        Ok(self)
    }

    pub fn append_raw(&mut self, field: impl Into<Cow<'a, [u8]>>) -> Result<&mut Self, HeaderInjection> {
        self.appended.push(validated_raw_field(field.into())?);
        Ok(self)
    }

    pub fn remove(&mut self, name: &str) -> Result<&mut Self, HeaderInjection> {
        validate_name(name)?;
        self.set_rule(name, None);
        Ok(self)
    }

    pub fn replace(&mut self, name: &str, value: &str, allow_utf8: bool) -> Result<&mut Self, MimeError> {
        let field = fold(name, value, allow_utf8)?;
        self.set_rule(name, Some(field.into_bytes()));
        Ok(self)
    }

    pub fn prepend_received(&mut self, value: &str) -> Result<&mut Self, MimeError> {
        self.prepend(header_names::RECEIVED, value, false)
    }

    pub fn prepend_return_path(&mut self, address: &str) -> Result<&mut Self, MimeError> {
        self.prepend(header_names::RETURN_PATH, &format!("<{address}>"), false)
    }

    pub fn prepend_authentication_results(&mut self, value: &str) -> Result<&mut Self, MimeError> {
        self.prepend(header_names::AUTHENTICATION_RESULTS, value, false)
    }

    fn set_rule(&mut self, name: &str, replacement: Option<Vec<u8>>) {
        match self.rules.iter_mut().find(|rule| rule.name.eq_ignore_ascii_case(name)) {
            Some(rule) => rule.replacement = replacement,
            None => self.rules.push(Rule { name: name.to_owned(), replacement }),
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let added: usize = self.prepended.iter().chain(&self.appended).map(|field| field.len()).sum();
        let mut output = Vec::with_capacity(self.message.len() + added + 256);
        for field in self.prepended.iter().rev() {
            output.extend_from_slice(field);
        }

        let block_end = self.write_original_fields(&mut output);
        for field in &self.appended {
            output.extend_from_slice(field);
        }

        match block_end {
            Some(separator) => output.extend_from_slice(&self.message[separator..]),
            None => output.extend_from_slice(b"\r\n"),
        }

        output
    }

    fn write_original_fields(&self, output: &mut Vec<u8>) -> Option<usize> {
        let data = self.message;
        let mut emitted = vec![false; self.rules.len()];
        let mut separator = None;
        let mut pos = 0;
        while pos < data.len() {
            let Some(field) = Field::read(data, pos) else {
                separator = Some(pos);
                break;
            };
            let rule = field
                .name(data)
                .and_then(|name| self.rules.iter().position(|rule| rule.name.as_bytes().eq_ignore_ascii_case(name)));
            match rule {
                None => {
                    output.extend_from_slice(&data[field.start..field.next]);
                    if field.next == field.end {
                        output.extend_from_slice(b"\r\n");
                    }
                }
                Some(index) if !emitted[index] => {
                    output.extend_from_slice(self.rules[index].replacement.as_deref().unwrap_or_default());
                    emitted[index] = true;
                }
                Some(_) => {}
            }

            pos = field.next;
        }

        for (rule, emitted) in self.rules.iter().zip(emitted) {
            if !emitted {
                output.extend_from_slice(rule.replacement.as_deref().unwrap_or_default());
            }
        }

        separator
    }
}

fn validated_raw_field(field: Cow<'_, [u8]>) -> Result<Cow<'_, [u8]>, HeaderInjection> {
    match raw_field_problem(&field) {
        None => Ok(field),
        Some(reason) => Err(HeaderInjection::new("raw header", reason)),
    }
}

fn raw_field_problem(field: &[u8]) -> Option<&'static str> {
    if field.len() < 4 || !field.ends_with(b"\r\n") {
        return Some("a raw header must end with CRLF");
    }

    for (index, line) in field.split_inclusive(|b| *b == b'\n').enumerate() {
        let Some(line) = line.strip_suffix(b"\r\n") else {
            return Some("a raw header must use CRLF line endings only");
        };
        if line.iter().any(|b| matches!(b, b'\r' | 0)) {
            return Some("a raw header must not contain bare CR or NUL");
        }

        let Some(first_byte) = line.first() else {
            return Some("a raw header must not contain an empty line");
        };
        if index > 0 {
            if !is_blank(*first_byte) {
                return Some("continuation lines of a raw header must start with space or tab");
            }

            continue;
        }

        match line.iter().position(|b| *b == b':') {
            None | Some(0) => return Some("a raw header must start with a field name and a colon"),
            Some(colon) if !line[..colon].iter().all(|b| matches!(b, 33..=126)) => {
                return Some("invalid character in the field name");
            }
            Some(_) => {}
        }
    }

    None
}
