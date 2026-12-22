use std::error::Error;
use std::fmt;
use std::str::FromStr;

use crate::authentication_results::model::{AuthenticationResults, MethodResult, ResultProperty};

pub const MAX_LENGTH: usize = 65_536;
const MAX_COMMENT_DEPTH: usize = 32;
const MAX_CLAUSES: usize = 256;
const MAX_PROPERTIES: usize = 64;
const MAX_VERSION_DIGITS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidAuthenticationResults;

type Parsed<T> = Result<T, InvalidAuthenticationResults>;

struct Cursor<'a> {
    rest: &'a str,
}

impl FromStr for AuthenticationResults {
    type Err = InvalidAuthenticationResults;

    fn from_str(field_body: &str) -> Parsed<Self> {
        let mut cursor = Cursor::new(field_body)?;
        let authserv_id = cursor.authserv_id()?;
        cursor.skip_blanks()?;
        let version = if cursor.is_at_digit() { Some(cursor.version()?) } else { None };
        cursor.expect(';')?;
        cursor.skip_blanks()?;
        let mut results = Vec::new();
        if cursor.take_none() {
            cursor.skip_blanks()?;
            return if cursor.is_at_end() {
                Ok(Self { authserv_id, version, results })
            } else {
                Err(InvalidAuthenticationResults)
            };
        }

        while !cursor.is_at_end() {
            if results.len() == MAX_CLAUSES {
                return Err(InvalidAuthenticationResults);
            }

            results.push(cursor.method_result()?);
            if cursor.take(';') {
                cursor.skip_blanks()?;
            }
        }

        if results.is_empty() {
            return Err(InvalidAuthenticationResults);
        }

        Ok(Self { authserv_id, version, results })
    }
}

impl FromStr for MethodResult {
    type Err = InvalidAuthenticationResults;

    fn from_str(clause: &str) -> Parsed<Self> {
        let mut cursor = Cursor::new(clause)?;
        cursor.skip_blanks()?;
        let result = cursor.method_result()?;
        if cursor.is_at_end() { Ok(result) } else { Err(InvalidAuthenticationResults) }
    }
}

pub fn read_authserv_id(field_body: &str) -> Result<String, InvalidAuthenticationResults> {
    Cursor::new(field_body)?.authserv_id()
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Parsed<Self> {
        if text.len() > MAX_LENGTH { Err(InvalidAuthenticationResults) } else { Ok(Self { rest: text }) }
    }

    fn authserv_id(&mut self) -> Parsed<String> {
        self.skip_blanks()?;
        self.value().and_then(|id| if id.is_empty() { Err(InvalidAuthenticationResults) } else { Ok(id) })
    }

    fn version(&mut self) -> Parsed<u16> {
        let digits = self.take_while(|c| c.is_ascii_digit());
        if digits.len() > MAX_VERSION_DIGITS {
            return Err(InvalidAuthenticationResults);
        }

        self.skip_blanks()?;
        digits.parse().map_err(|_| InvalidAuthenticationResults)
    }

    fn method_result(&mut self) -> Parsed<MethodResult> {
        let method = self.keyword("")?;
        self.skip_blanks()?;
        let method_version = if self.take('/') {
            self.skip_blanks()?;
            Some(self.version()?)
        } else {
            None
        };
        self.expect('=')?;
        self.skip_blanks()?;
        let mut parsed = MethodResult::known(&method, &self.keyword("")?);
        parsed.method_version = method_version;
        parsed.comment = self.skip_blanks()?;
        while !self.is_at_end() && !self.rest.starts_with(';') {
            self.reason_or_property(&mut parsed)?;
            let comment = self.skip_blanks()?;
            parsed.comment = parsed.comment.or(comment);
            if parsed.properties.len() > MAX_PROPERTIES {
                return Err(InvalidAuthenticationResults);
            }
        }

        Ok(parsed)
    }

    fn reason_or_property(&mut self, parsed: &mut MethodResult) -> Parsed<()> {
        let first = self.keyword("_")?;
        self.skip_blanks()?;
        if first == "reason" && self.take('=') {
            self.skip_blanks()?;
            parsed.reason = Some(self.value()?);
            return Ok(());
        }

        if first.contains('_') {
            return Err(InvalidAuthenticationResults);
        }

        self.expect('.')?;
        self.skip_blanks()?;
        let name = self.keyword("_")?;
        self.skip_blanks()?;
        self.expect('=')?;
        self.skip_blanks()?;
        parsed.properties.push(ResultProperty::known(&first, &name, &self.value()?));
        Ok(())
    }

    fn keyword(&mut self, also_allowed: &str) -> Parsed<String> {
        let keyword = self.take_while(|c| c.is_ascii_alphanumeric() || c == '-' || also_allowed.contains(c));
        if keyword.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            Ok(keyword.to_ascii_lowercase())
        } else {
            Err(InvalidAuthenticationResults)
        }
    }

    fn value(&mut self) -> Parsed<String> {
        if self.take('"') {
            return self.quoted_text();
        }

        let value = self.take_while(|c| !matches!(c, ' ' | '\t' | '\r' | '\n' | ';' | '('));
        if value.is_empty() { Err(InvalidAuthenticationResults) } else { Ok(value.to_owned()) }
    }

    fn quoted_text(&mut self) -> Parsed<String> {
        let mut text = String::new();
        while let Some(c) = self.next() {
            match c {
                '\\' => text.push(self.next().unwrap_or(c)),
                '"' => return Ok(text),
                _ => text.push(without_line_break(c)),
            }
        }

        Err(InvalidAuthenticationResults)
    }

    fn skip_blanks(&mut self) -> Parsed<Option<String>> {
        let mut comments: Option<String> = None;
        loop {
            self.take_while(|c| matches!(c, ' ' | '\t' | '\r' | '\n'));
            if !self.take('(') {
                return Ok(comments);
            }

            let comment = self.comment()?;
            match &mut comments {
                Some(known) => {
                    known.push(' ');
                    known.push_str(&comment);
                }
                None => comments = Some(comment),
            }
        }
    }

    fn comment(&mut self) -> Parsed<String> {
        let mut text = String::new();
        let mut depth = 1;
        while let Some(c) = self.next() {
            match c {
                '\\' => text.push(self.next().unwrap_or(c)),
                '(' if depth == MAX_COMMENT_DEPTH => return Err(InvalidAuthenticationResults),
                '(' => {
                    depth += 1;
                    text.push(c);
                }
                ')' if depth == 1 => return Ok(text),
                ')' => {
                    depth -= 1;
                    text.push(c);
                }
                _ => text.push(without_line_break(c)),
            }
        }

        Err(InvalidAuthenticationResults)
    }

    fn take_none(&mut self) -> bool {
        let after = self.rest.get(4..).filter(|_| self.rest[..4].eq_ignore_ascii_case("none"));
        match after {
            Some(after) if after.chars().next().is_none_or(|c| c.is_whitespace() || c == '(') => {
                self.rest = after;
                true
            }
            _ => false,
        }
    }

    fn next(&mut self) -> Option<char> {
        let mut chars = self.rest.chars();
        let next = chars.next()?;
        self.rest = chars.as_str();
        Some(next)
    }

    fn take(&mut self, expected: char) -> bool {
        let after = self.rest.strip_prefix(expected);
        self.rest = after.unwrap_or(self.rest);
        after.is_some()
    }

    fn expect(&mut self, expected: char) -> Parsed<()> {
        if self.take(expected) { Ok(()) } else { Err(InvalidAuthenticationResults) }
    }

    fn take_while(&mut self, is_wanted: impl Fn(char) -> bool) -> &'a str {
        let end = self.rest.find(|c: char| !is_wanted(c)).unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at(end);
        self.rest = rest;
        taken
    }

    fn is_at_digit(&self) -> bool {
        self.rest.starts_with(|c: char| c.is_ascii_digit())
    }

    fn is_at_end(&self) -> bool {
        self.rest.is_empty()
    }
}

fn without_line_break(c: char) -> char {
    if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c }
}

impl fmt::Display for InvalidAuthenticationResults {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a valid Authentication-Results value (authserv-id; method=result ...)")
    }
}

impl Error for InvalidAuthenticationResults {}
