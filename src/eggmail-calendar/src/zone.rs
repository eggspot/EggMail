use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, UtcOffset};

use crate::component::Component;
use crate::content_line::ContentLine;
use crate::event_time::{EventTime, written_local};
use crate::recurrence::Recurrence;
use crate::zone_database::{self, YearlyRule};

const DAY_SECONDS: i64 = 86_400;
const LAST_YEAR: i32 = 2100;
const MOST_CHANGES: usize = 4_000;
const MOST_OBSERVANCES: usize = 200;
const LONGEST_OFFSET: i32 = 26 * 3_600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    id: String,
    first_offset: i32,
    changes: Vec<(i64, i32)>,
    yearly: Option<YearlyRule>,
}

impl Zone {
    pub fn utc() -> Self {
        Self { id: "UTC".to_owned(), first_offset: 0, changes: Vec::new(), yearly: None }
    }

    pub fn named(name: &str) -> Option<Self> {
        let mut name = name.trim().trim_start_matches('/');
        let known = loop {
            if let Some(known) = zone_database::read(name) {
                break known;
            }

            name = name.split_once('/')?.1;
        };
        let mut changes = known.changes;
        if let Some(yearly) = &known.yearly {
            let after = changes.last().map_or(i64::MIN, |(at, _)| *at);
            let first_year = changes.last().map_or(1970, |(at, _)| year_of(*at));
            changes.extend(yearly.changes(first_year..=LAST_YEAR).into_iter().filter(|(at, _)| *at > after));
        }

        Some(Self { id: known.name, first_offset: known.first_offset, changes, yearly: known.yearly })
    }

    pub fn of_component(component: &Component) -> Option<Self> {
        let id = component.text_of("TZID")?;
        let mut first: Option<(i64, i32)> = None;
        let mut changes = Vec::new();
        for observance in component.children.iter().take(MOST_OBSERVANCES) {
            let from = parse_offset(&observance.first("TZOFFSETFROM")?.value)?;
            let to = parse_offset(&observance.first("TZOFFSETTO")?.value)?;
            let start = EventTime::of_line(observance.first("DTSTART")?).ok()?.local();
            for onset in onsets_of(observance, start, from) {
                let at = seconds_of(onset) - i64::from(from);
                first = first.filter(|(earliest, _)| *earliest <= at).or(Some((at, from)));
                changes.push((at, to));
            }
        }

        changes.sort_unstable();
        changes.truncate(MOST_CHANGES);
        Some(Self { id, first_offset: first?.1, changes, yearly: None })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn offset_at(&self, at: i64) -> i32 {
        let after = self.changes.partition_point(|(change, _)| *change <= at);
        after.checked_sub(1).map_or(self.first_offset, |index| self.changes[index].1)
    }

    pub fn to_utc(&self, local: PrimitiveDateTime) -> OffsetDateTime {
        let local = seconds_of(local);
        let around = [local - DAY_SECONDS, local, local + DAY_SECONDS].map(|at| self.offset_at(at));
        let is_right = |offset: &&i32| self.offset_at(local - i64::from(**offset)) == **offset;
        let right = around.iter().filter(is_right).max();
        let offset = right.or_else(|| around.iter().min()).copied().unwrap_or_default();
        time_of(local - i64::from(offset))
    }

    pub fn to_local(&self, at: OffsetDateTime) -> PrimitiveDateTime {
        let at = at.unix_timestamp();
        crate::event_time::in_utc(time_of(at + i64::from(self.offset_at(at))))
    }

    pub fn to_component(&self) -> Component {
        let mut component = Component::new("VTIMEZONE");
        component.lines.push(ContentLine::new("TZID", self.id.as_str()));
        match &self.yearly {
            Some(yearly) if yearly.has_plain_times() => component.children.extend(yearly.to_observances()),
            _ => component.children.extend(self.listed_observances()),
        }

        component
    }

    fn listed_observances(&self) -> Vec<Component> {
        let since = seconds_of(PrimitiveDateTime::new(first_day(2015), time::Time::MIDNIGHT));
        let before = self.offset_at(since);
        let mut observances = vec![observance("STANDARD", time_of(since), before, before, "")];
        let mut from = before;
        for (at, to) in self.changes.iter().filter(|(at, _)| *at > since && year_of(*at) <= 2050) {
            let kind = if *to > from { "DAYLIGHT" } else { "STANDARD" };
            observances.push(observance(kind, time_of(*at + i64::from(from)), from, *to, ""));
            from = *to;
        }

        observances
    }
}

pub(crate) fn observance(kind: &str, start: OffsetDateTime, from: i32, to: i32, rule: &str) -> Component {
    let mut observance = Component::new(kind);
    let local = crate::event_time::in_utc(start);
    observance.lines.push(ContentLine::new("DTSTART", written_local(local)));
    observance.lines.push(ContentLine::new("TZOFFSETFROM", written_offset(from)));
    observance.lines.push(ContentLine::new("TZOFFSETTO", written_offset(to)));
    if !rule.is_empty() {
        observance.lines.push(ContentLine::new("RRULE", rule));
    }

    observance
}

fn onsets_of(observance: &Component, start: PrimitiveDateTime, from: i32) -> Vec<PrimitiveDateTime> {
    let mut onsets = vec![start];
    for line in observance.all("RDATE") {
        onsets.extend(EventTime::all_of_line(line).unwrap_or_default().iter().map(EventTime::local));
    }

    let rule = observance.first("RRULE").and_then(|line| Recurrence::parse(&line.value).ok());
    if let Some(rule) = rule {
        let latest = PrimitiveDateTime::new(first_day(LAST_YEAR), time::Time::MIDNIGHT);
        let last = match &rule.until {
            Some(EventTime::Utc(until)) => {
                crate::event_time::in_utc(until.saturating_add(Duration::seconds(i64::from(from))))
            }
            Some(until) => until.local(),
            None => latest,
        };
        onsets.extend(rule.occurrences(start, Some(last.min(latest))).skip(1).take(MOST_CHANGES / 2));
    }

    onsets
}

fn first_day(year: i32) -> Date {
    Date::from_calendar_date(year, Month::January, 1).unwrap_or(Date::MIN)
}

fn parse_offset(text: &str) -> Option<i32> {
    let text = text.trim();
    let (sign, digits) = match text.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    if !matches!(digits.len(), 4 | 6) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let part = |start: usize| digits.get(start..start + 2).map_or(Some(0), |part| part.parse::<i32>().ok());
    let seconds = part(0)? * 3_600 + part(2)? * 60 + part(4)?;
    (seconds <= LONGEST_OFFSET).then_some(sign * seconds)
}

fn written_offset(offset: i32) -> String {
    let (sign, seconds) = (if offset < 0 { '-' } else { '+' }, offset.unsigned_abs());
    let text = format!("{sign}{:02}{:02}", seconds / 3_600, seconds / 60 % 60);
    if seconds.is_multiple_of(60) { text } else { format!("{text}{:02}", seconds % 60) }
}

pub(crate) fn seconds_of(local: PrimitiveDateTime) -> i64 {
    local.assume_offset(UtcOffset::UTC).unix_timestamp()
}

pub(crate) fn time_of(seconds: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(seconds).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

pub(crate) fn year_of(seconds: i64) -> i32 {
    time_of(seconds).year()
}
