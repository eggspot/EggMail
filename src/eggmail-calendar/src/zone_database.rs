use std::ops::RangeInclusive;

use time::{Date, Duration, Month, PrimitiveDateTime, Time, Weekday};

use crate::component::Component;
use crate::zone::{observance, seconds_of, time_of};

const HEADER_BYTES: usize = 44;
const DAY_SECONDS: i32 = 86_400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KnownZone {
    pub(crate) name: String,
    pub(crate) first_offset: i32,
    pub(crate) changes: Vec<(i64, i32)>,
    pub(crate) yearly: Option<YearlyRule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct YearlyRule {
    standard: i32,
    daylight: i32,
    daylight_begins: ChangeDay,
    daylight_ends: ChangeDay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChangeDay {
    month: Month,
    week: u8,
    weekday: Weekday,
    second: i32,
}

struct Header {
    is_utc_count: usize,
    is_standard_count: usize,
    leap_count: usize,
    change_count: usize,
    kind_count: usize,
    name_bytes: usize,
}

pub(crate) fn read(name: &str) -> Option<KnownZone> {
    let (name, data) = jiff_tzdb::get(name)?;
    parse(name, data)
}

fn parse(name: &str, data: &[u8]) -> Option<KnownZone> {
    let first = Header::read(data)?;
    let data = data.get(HEADER_BYTES + first.length(4)..)?;
    let header = Header::read(data)?;
    let body = data.get(HEADER_BYTES..)?;
    let (times, rest) = body.split_at_checked(header.change_count * 8)?;
    let (indexes, rest) = rest.split_at_checked(header.change_count)?;
    let kinds = rest.get(..header.kind_count * 6)?;
    let offset_of = |index: usize| {
        let kind = kinds.get(index * 6..index * 6 + 4)?;
        Some(i32::from_be_bytes(kind.try_into().ok()?))
    };
    let mut changes = Vec::with_capacity(header.change_count);
    for (time, index) in times.chunks_exact(8).zip(indexes) {
        changes.push((i64::from_be_bytes(time.try_into().ok()?), offset_of(usize::from(*index))?));
    }

    let footer = body.get(header.length(8)..).and_then(|footer| std::str::from_utf8(footer).ok()).unwrap_or_default();
    let (standard, yearly) = read_footer(footer.trim_matches('\n'))?;
    if changes.is_empty() && yearly.is_none() {
        return Some(KnownZone { name: name.to_owned(), first_offset: standard, changes, yearly });
    }

    Some(KnownZone { name: name.to_owned(), first_offset: offset_of(0)?, changes, yearly })
}

impl Header {
    fn read(data: &[u8]) -> Option<Self> {
        if !data.starts_with(b"TZif") {
            return None;
        }

        let count = |index: usize| {
            let start = 20 + index * 4;
            usize::try_from(u32::from_be_bytes(data.get(start..start + 4)?.try_into().ok()?)).ok()
        };
        Some(Self {
            is_utc_count: count(0)?,
            is_standard_count: count(1)?,
            leap_count: count(2)?,
            change_count: count(3)?,
            kind_count: count(4)?,
            name_bytes: count(5)?,
        })
    }

    fn length(&self, time_bytes: usize) -> usize {
        self.change_count * (time_bytes + 1)
            + self.kind_count * 6
            + self.name_bytes
            + self.leap_count * (time_bytes + 4)
            + self.is_standard_count
            + self.is_utc_count
    }
}

fn read_footer(text: &str) -> Option<(i32, Option<YearlyRule>)> {
    let rest = without_name(text)?;
    let (standard, rest) = read_time(rest)?;
    let standard = -standard;
    if rest.is_empty() {
        return Some((standard, None));
    }

    let rest = without_name(rest)?;
    let (daylight, rest) = if rest.starts_with(',') {
        (standard + 3_600, rest)
    } else {
        let (daylight, rest) = read_time(rest)?;
        (-daylight, rest)
    };
    let mut days = rest.strip_prefix(',')?.split(',');
    let (daylight_begins, daylight_ends) = (ChangeDay::read(days.next()?)?, ChangeDay::read(days.next()?)?);
    Some((standard, Some(YearlyRule { standard, daylight, daylight_begins, daylight_ends })))
}

fn without_name(text: &str) -> Option<&str> {
    match text.strip_prefix('<') {
        Some(quoted) => quoted.split_once('>').map(|(_, rest)| rest),
        None => Some(text.trim_start_matches(|character: char| character.is_ascii_alphabetic())),
    }
}

fn read_time(text: &str) -> Option<(i32, &str)> {
    let end = text.find(|character: char| !matches!(character, '0'..='9' | ':' | '+' | '-')).unwrap_or(text.len());
    let (time, rest) = text.split_at(end);
    let (sign, digits) = match time.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, time.strip_prefix('+').unwrap_or(time)),
    };
    let mut seconds = 0;
    let mut unit = 3_600;
    for part in digits.split(':').take(3) {
        seconds += part.parse::<i32>().ok().filter(|part| *part <= 200)? * unit;
        unit /= 60;
    }

    Some((sign * seconds, rest))
}

impl ChangeDay {
    fn read(text: &str) -> Option<Self> {
        let (day, time) = text.split_once('/').unwrap_or((text, "2"));
        let mut parts = day.strip_prefix('M')?.split('.');
        let month = Month::try_from(parts.next()?.parse::<u8>().ok()?).ok()?;
        let week = parts.next()?.parse::<u8>().ok().filter(|week| (1..=5).contains(week))?;
        let weekday = parts.next()?.parse::<u8>().ok().filter(|day| *day < 7)?;
        let (second, rest) = read_time(time)?;
        rest.is_empty().then_some(Self { month, week, weekday: Weekday::Sunday.nth_next(weekday), second })
    }

    fn day_in(&self, year: i32) -> Option<Date> {
        let first = Date::from_calendar_date(year, self.month, 1).ok()?;
        let wait = (7 + self.weekday.number_days_from_sunday() - first.weekday().number_days_from_sunday()) % 7;
        let day = 1 + wait + (self.week - 1) * 7;
        let day = if day > self.month.length(year) { day - 7 } else { day };
        Date::from_calendar_date(year, self.month, day).ok()
    }

    fn local_in(&self, year: i32) -> Option<PrimitiveDateTime> {
        let midnight = PrimitiveDateTime::new(self.day_in(year)?, Time::MIDNIGHT);
        midnight.checked_add(Duration::seconds(i64::from(self.second)))
    }

    fn is_plain(&self) -> bool {
        (0..DAY_SECONDS).contains(&self.second)
    }

    fn to_rule(self) -> String {
        let position = if self.week == 5 { "-1".to_owned() } else { self.week.to_string() };
        let day = match self.weekday {
            Weekday::Monday => "MO",
            Weekday::Tuesday => "TU",
            Weekday::Wednesday => "WE",
            Weekday::Thursday => "TH",
            Weekday::Friday => "FR",
            Weekday::Saturday => "SA",
            Weekday::Sunday => "SU",
        };
        format!("FREQ=YEARLY;BYMONTH={};BYDAY={position}{day}", u8::from(self.month))
    }
}

impl YearlyRule {
    pub(crate) fn changes(&self, years: RangeInclusive<i32>) -> Vec<(i64, i32)> {
        let mut changes = Vec::new();
        for year in years {
            let begins = self.daylight_begins.local_in(year);
            let ends = self.daylight_ends.local_in(year);
            changes.extend(begins.map(|at| (seconds_of(at) - i64::from(self.standard), self.daylight)));
            changes.extend(ends.map(|at| (seconds_of(at) - i64::from(self.daylight), self.standard)));
        }

        changes.sort_unstable();
        changes
    }

    pub(crate) fn has_plain_times(&self) -> bool {
        self.daylight_begins.is_plain() && self.daylight_ends.is_plain()
    }

    pub(crate) fn to_observances(&self) -> Vec<Component> {
        let start_of = |day: &ChangeDay| day.local_in(1970).map_or(time_of(0), PrimitiveDateTime::assume_utc);
        vec![
            observance(
                "STANDARD",
                start_of(&self.daylight_ends),
                self.daylight,
                self.standard,
                &self.daylight_ends.to_rule(),
            ),
            observance(
                "DAYLIGHT",
                start_of(&self.daylight_begins),
                self.standard,
                self.daylight,
                &self.daylight_begins.to_rule(),
            ),
        ]
    }
}
