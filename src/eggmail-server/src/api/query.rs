use std::borrow::Cow;

use http::Uri;
use time::format_description::well_known::Iso8601;
use time::{Date, OffsetDateTime, PrimitiveDateTime, UtcOffset};
use url::form_urlencoded;
use uuid::Uuid;

use super::errors::{ApiError, FieldErrors};
use super::text::{has_unsafe_character, is_longer_than};

const DEFAULT_MAX_CURSOR_CHARS: usize = 512;
const MAX_ID_CHARS: usize = 64;

pub struct QueryReader<'a> {
    values: Vec<(Cow<'a, str>, Cow<'a, str>)>,
    errors: FieldErrors,
}

impl<'a> QueryReader<'a> {
    pub fn of(uri: &'a Uri) -> Self {
        let values = form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes()).collect();
        Self { values, errors: FieldErrors::default() }
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        let value = self.values.iter().find(|(existing, _)| existing == name).map(|(_, value)| value.as_ref());
        value.filter(|value| !value.is_empty())
    }

    pub fn text(&mut self, name: &'static str, max_chars: usize) -> Option<String> {
        let value = self.value(name)?.to_owned();
        if is_longer_than(&value, max_chars) {
            self.refuse(name, format!("At most {max_chars} characters."));
            return None;
        }

        if has_unsafe_character(&value) {
            self.refuse(name, "Must not contain control characters.");
            return None;
        }

        Some(value)
    }

    pub fn cursor(&mut self) -> Option<String> {
        self.text("cursor", DEFAULT_MAX_CURSOR_CHARS)
    }

    pub fn number(&mut self, name: &'static str, default: usize, min: usize, max: usize) -> usize {
        let Some(text) = self.value(name) else {
            return default;
        };
        let is_digits = text.bytes().all(|byte| byte.is_ascii_digit());
        match text.parse().ok().filter(|number| is_digits && (min..=max).contains(number)) {
            Some(number) => number,
            None => {
                self.refuse(name, format!("Must be a whole number from {min} to {max}."));
                default
            }
        }
    }

    pub fn time(&mut self, name: &'static str) -> Option<OffsetDateTime> {
        let parsed = parse_time(self.value(name)?);
        if parsed.is_none() {
            self.refuse(name, "Not a valid ISO 8601 timestamp between the years 2000 and 2100.");
        }

        parsed
    }

    pub fn id(&mut self, name: &'static str) -> Option<Uuid> {
        let text = self.text(name, MAX_ID_CHARS)?;
        let id = parse_id(&text);
        if id.is_none() {
            self.refuse(name, "Not a valid id.");
        }

        id
    }

    pub fn one_of<T>(
        &mut self,
        name: &'static str,
        parse: impl FnOnce(&str) -> Option<T>,
        problem: impl Into<Cow<'static, str>>,
    ) -> Option<T> {
        let parsed = parse(self.value(name)?);
        if parsed.is_none() {
            self.refuse(name, problem);
        }

        parsed
    }

    pub fn flag(&mut self, name: &'static str) -> Option<bool> {
        self.one_of(name, |text| text.parse().ok(), "Must be one of: true, false.")
    }

    pub fn refuse(&mut self, name: &'static str, problem: impl Into<Cow<'static, str>>) {
        self.errors.add(name, problem);
    }

    pub fn check(&mut self) -> Result<(), ApiError> {
        self.errors.check_so_far()
    }
}

pub fn parse_id(text: &str) -> Option<Uuid> {
    matches!(text.len(), 32 | 36).then(|| Uuid::try_parse(text).ok()).flatten()
}

pub fn parse_time(text: &str) -> Option<OffsetDateTime> {
    let with_offset = || OffsetDateTime::parse(text, &Iso8601::DEFAULT).ok();
    let in_utc = || PrimitiveDateTime::parse(text, &Iso8601::DEFAULT).ok().map(PrimitiveDateTime::assume_utc);
    let at_midnight = || Date::parse(text, &Iso8601::DEFAULT).ok().map(|date| date.midnight().assume_utc());
    let at = with_offset().or_else(in_utc).or_else(at_midnight)?.checked_to_offset(UtcOffset::UTC)?;
    (2000..=2100).contains(&at.year()).then_some(at)
}
