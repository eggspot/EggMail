use time::{Date, Month, OffsetDateTime, Time, UtcOffset};

use crate::field_scanner::skip_cfws;

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MAX_OFFSET_MINUTES: i32 = 14 * 60;

pub fn format(value: OffsetDateTime) -> String {
    let offset = value.offset();
    let minutes = offset.whole_minutes().unsigned_abs();
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} {}{:02}{:02}",
        DAYS[usize::from(value.weekday().number_days_from_sunday())],
        value.day(),
        MONTHS[usize::from(u8::from(value.month())) - 1],
        value.year(),
        value.hour(),
        value.minute(),
        value.second(),
        if offset.is_negative() { '-' } else { '+' },
        minutes / 60,
        minutes % 60
    )
}

pub fn parse(text: &str) -> Option<OffsetDateTime> {
    let mut scanner = Scanner { text, pos: 0 };
    scanner.skip_day_name();
    let day = scanner.number(1, 2)?.value;
    let month = month_of(scanner.word())?;
    let year = scanner.year()?;
    let hour = scanner.number(1, 2)?.value;
    if !scanner.take(b':') {
        return None;
    }

    let minute = scanner.number(1, 2)?.value;
    let second = if scanner.take(b':') { scanner.number(1, 2)?.value } else { 0 };
    let offset = scanner.offset()?;
    let second_without_leap = if second == 60 { 59 } else { second };
    let date = Date::from_calendar_date(i32::from(year), month, u8::try_from(day).ok()?).ok()?;
    let time =
        Time::from_hms(u8::try_from(hour).ok()?, u8::try_from(minute).ok()?, u8::try_from(second_without_leap).ok()?)
            .ok()?;
    let value = OffsetDateTime::new_in_offset(date, time, offset);
    let in_utc = value.checked_to_offset(UtcOffset::UTC)?;
    (year >= 1 && in_utc.year() >= 1).then_some(value)
}

struct Number {
    value: u16,
    digits: usize,
}

struct Scanner<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Scanner<'a> {
    fn skip_blanks(&mut self) {
        self.pos = skip_cfws(self.text, self.pos);
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    fn take(&mut self, expected: u8) -> bool {
        self.skip_blanks();
        let found = self.peek() == Some(expected);
        self.pos += usize::from(found);
        found
    }

    fn word(&mut self) -> &'a str {
        self.skip_blanks();
        let rest = &self.text[self.pos..];
        let length = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        self.pos += length;
        &rest[..length]
    }

    fn skip_day_name(&mut self) {
        self.skip_blanks();
        let start = self.pos;
        let word = self.word();
        if DAYS.iter().any(|day| starts_with_ignore_case(word, day)) {
            self.take(b',');
        } else {
            self.pos = start;
        }
    }

    fn number(&mut self, min_digits: usize, max_digits: usize) -> Option<Number> {
        self.skip_blanks();
        let rest = &self.text[self.pos..];
        let digits = rest.bytes().take(max_digits).take_while(u8::is_ascii_digit).count();
        if digits < min_digits {
            return None;
        }

        self.pos += digits;
        rest[..digits].parse().ok().map(|value| Number { value, digits })
    }

    fn year(&mut self) -> Option<u16> {
        let year = self.number(2, 4)?;
        Some(match year.digits {
            2 if year.value < 50 => year.value + 2000,
            2 | 3 => year.value + 1900,
            _ => year.value,
        })
    }

    fn offset(&mut self) -> Option<UtcOffset> {
        self.skip_blanks();
        match self.peek() {
            None => Some(UtcOffset::UTC),
            Some(sign @ (b'+' | b'-')) => {
                self.pos += 1;
                let rest = &self.text[self.pos..];
                if !rest.starts_with(|c: char| c.is_ascii_digit()) {
                    return None;
                }

                let zone = self.number(2, 4)?;
                let (hours, minutes) =
                    if zone.digits == 2 { (zone.value, 0) } else { (zone.value / 100, zone.value % 100) };
                let total = i32::from(hours) * 60 + i32::from(minutes);
                if minutes > 59 || total > MAX_OFFSET_MINUTES {
                    return None;
                }

                UtcOffset::from_whole_seconds(if sign == b'-' { -total * 60 } else { total * 60 }).ok()
            }
            Some(_) => zone_hours(self.word()).and_then(|hours| UtcOffset::from_hms(hours, 0, 0).ok()),
        }
    }
}

fn zone_hours(name: &str) -> Option<i8> {
    if name.is_empty() {
        return None;
    }

    Some(match name.to_ascii_uppercase().as_str() {
        "EDT" => -4,
        "EST" | "CDT" => -5,
        "CST" | "MDT" => -6,
        "MST" | "PDT" => -7,
        "PST" => -8,
        _ => 0,
    })
}

fn month_of(word: &str) -> Option<Month> {
    let index = MONTHS.iter().position(|month| starts_with_ignore_case(word, month))?;
    Month::try_from(u8::try_from(index + 1).ok()?).ok()
}

fn starts_with_ignore_case(word: &str, prefix: &str) -> bool {
    word.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}
