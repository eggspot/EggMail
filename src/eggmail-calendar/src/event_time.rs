use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

use crate::CalendarError;
use crate::content_line::ContentLine;
use crate::zone::Zone;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventTime {
    Date(Date),
    Utc(OffsetDateTime),
    Local { at: PrimitiveDateTime, zone: Option<String> },
}

impl EventTime {
    pub fn of_line(line: &ContentLine) -> Result<Self, CalendarError> {
        Self::parse(&line.value, line.parameter("TZID")).ok_or(CalendarError::InvalidTime)
    }

    pub fn all_of_line(line: &ContentLine) -> Result<Vec<Self>, CalendarError> {
        let start_of_period = |value: &str| value.split('/').next().unwrap_or_default().to_owned();
        let values = line.value.split(',').map(start_of_period).filter(|value| !value.is_empty());
        let read = values.map(|value| Self::parse(&value, line.parameter("TZID")).ok_or(CalendarError::InvalidTime));
        read.collect()
    }

    pub fn parse(value: &str, zone: Option<&str>) -> Option<Self> {
        let value = value.trim();
        if let Some(date) = parse_date(value) {
            return Some(Self::Date(date));
        }

        match value.strip_suffix(['Z', 'z']) {
            Some(utc) => Some(Self::Utc(parse_local(utc)?.assume_utc())),
            None => Some(Self::Local { at: parse_local(value)?, zone: zone.map(str::to_owned) }),
        }
    }

    pub fn is_date(&self) -> bool {
        matches!(self, Self::Date(_))
    }

    pub fn zone(&self) -> Option<&str> {
        match self {
            Self::Local { zone, .. } => zone.as_deref(),
            Self::Date(_) | Self::Utc(_) => None,
        }
    }

    pub fn local(&self) -> PrimitiveDateTime {
        match self {
            Self::Date(date) => date.midnight(),
            Self::Utc(at) => in_utc(*at),
            Self::Local { at, .. } => *at,
        }
    }

    #[must_use]
    pub fn moved_to(&self, local: PrimitiveDateTime) -> Self {
        match self {
            Self::Date(_) => Self::Date(local.date()),
            Self::Utc(_) => Self::Utc(local.assume_utc()),
            Self::Local { zone, .. } => Self::Local { at: local, zone: zone.clone() },
        }
    }

    pub fn to_utc(&self, zone: &Zone) -> OffsetDateTime {
        match self {
            Self::Utc(at) => *at,
            Self::Date(_) | Self::Local { .. } => zone.to_utc(self.local()),
        }
    }

    pub fn to_line(&self, name: &str) -> ContentLine {
        let line = ContentLine::new(name, self.written());
        match self {
            Self::Date(_) => line.with("VALUE", "DATE"),
            Self::Local { zone: Some(zone), .. } => line.with("TZID", zone.as_str()),
            Self::Utc(_) | Self::Local { zone: None, .. } => line,
        }
    }

    pub fn written(&self) -> String {
        match self {
            Self::Date(date) => written_date(*date),
            Self::Utc(at) => format!("{}Z", written_local(in_utc(*at))),
            Self::Local { at, .. } => written_local(*at),
        }
    }
}

pub fn in_utc(at: OffsetDateTime) -> PrimitiveDateTime {
    let at = at.to_offset(UtcOffset::UTC);
    PrimitiveDateTime::new(at.date(), at.time())
}

pub fn parse_date(value: &str) -> Option<Date> {
    if value.len() != 8 {
        return None;
    }

    let month = Month::try_from(u8::try_from(number(value, 4, 6)?).ok()?).ok()?;
    Date::from_calendar_date(i32::from(number(value, 0, 4)?), month, u8::try_from(number(value, 6, 8)?).ok()?).ok()
}

fn parse_local(value: &str) -> Option<PrimitiveDateTime> {
    let (date, time) = value.split_once(['T', 't'])?;
    if time.len() != 6 && time.len() != 4 {
        return None;
    }

    let part = |start: usize| number(time, start, start + 2).and_then(|part| u8::try_from(part).ok());
    let second = if time.len() == 6 { part(4)?.min(59) } else { 0 };
    Some(PrimitiveDateTime::new(parse_date(date)?, Time::from_hms(part(0)?, part(2)?, second).ok()?))
}

fn number(text: &str, start: usize, end: usize) -> Option<u16> {
    let digits = text.get(start..end).filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))?;
    digits.parse().ok()
}

pub(crate) fn written_date(date: Date) -> String {
    format!("{:04}{:02}{:02}", date.year(), u8::from(date.month()), date.day())
}

pub(crate) fn written_local(at: PrimitiveDateTime) -> String {
    format!("{}T{:02}{:02}{:02}", written_date(at.date()), at.hour(), at.minute(), at.second())
}

pub(crate) fn parse_duration(value: &str) -> Option<time::Duration> {
    let value = value.trim();
    let (is_negative, rest) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value.strip_prefix('+').unwrap_or(value)),
    };
    let mut seconds: i64 = 0;
    let mut digits = String::new();
    let mut is_empty = true;
    for character in rest.strip_prefix('P')?.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            continue;
        }

        if character == 'T' && digits.is_empty() {
            continue;
        }

        let unit = match character {
            'W' => 7 * 86_400,
            'D' => 86_400,
            'H' => 3_600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        let count: i64 = digits.parse().ok()?;
        seconds = seconds.checked_add(count.checked_mul(unit)?)?;
        digits.clear();
        is_empty = false;
    }

    if is_empty || !digits.is_empty() {
        return None;
    }

    Some(time::Duration::seconds(if is_negative { -seconds } else { seconds }))
}
