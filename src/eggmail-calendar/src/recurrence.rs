use std::fmt::Write as _;

use time::{Date, Duration, Month, PrimitiveDateTime, Time, Weekday};

use crate::CalendarError;
use crate::event_time::EventTime;

const MOST_EMPTY_PERIODS: usize = 2_000;
const LONGEST_RULE: usize = 2_000;
const MOST_NUMBERS: usize = 400;
const LONGEST_INTERVAL: u32 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frequency {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recurrence {
    pub frequency: Frequency,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<EventTime>,
    pub months: Vec<u8>,
    pub week_numbers: Vec<i32>,
    pub year_days: Vec<i32>,
    pub month_days: Vec<i32>,
    pub weekdays: Vec<(Option<i32>, Weekday)>,
    pub hours: Vec<u8>,
    pub minutes: Vec<u8>,
    pub seconds: Vec<u8>,
    pub positions: Vec<i32>,
    pub week_start: Weekday,
}

impl Recurrence {
    pub fn every(frequency: Frequency) -> Self {
        Self {
            frequency,
            interval: 1,
            count: None,
            until: None,
            months: Vec::new(),
            week_numbers: Vec::new(),
            year_days: Vec::new(),
            month_days: Vec::new(),
            weekdays: Vec::new(),
            hours: Vec::new(),
            minutes: Vec::new(),
            seconds: Vec::new(),
            positions: Vec::new(),
            week_start: Weekday::Monday,
        }
    }

    pub fn parse(rule: &str) -> Result<Self, CalendarError> {
        let invalid = CalendarError::InvalidRecurrence;
        if rule.len() > LONGEST_RULE {
            return Err(invalid);
        }

        let mut read = Self::every(Frequency::Daily);
        let mut has_frequency = false;
        for part in rule.trim().split(';').filter(|part| !part.is_empty()) {
            let (name, value) = part.split_once('=').ok_or(invalid)?;
            match name.to_ascii_uppercase().as_str() {
                "FREQ" => {
                    read.frequency = Frequency::named(value).ok_or(invalid)?;
                    has_frequency = true;
                }
                "INTERVAL" => {
                    read.interval = value.parse().ok().filter(|n| (1..=LONGEST_INTERVAL).contains(n)).ok_or(invalid)?;
                }
                "COUNT" => read.count = Some(value.parse().map_err(|_| invalid)?),
                "UNTIL" => read.until = Some(EventTime::parse(value, None).ok_or(invalid)?),
                "BYMONTH" => read.months = small_numbers(value, 1, 12)?,
                "BYWEEKNO" => read.week_numbers = numbers(value, 53)?,
                "BYYEARDAY" => read.year_days = numbers(value, 366)?,
                "BYMONTHDAY" => read.month_days = numbers(value, 31)?,
                "BYDAY" => read.weekdays = weekdays(value)?,
                "BYHOUR" => read.hours = small_numbers(value, 0, 23)?,
                "BYMINUTE" => read.minutes = small_numbers(value, 0, 59)?,
                "BYSECOND" => read.seconds = small_numbers(value, 0, 59)?,
                "BYSETPOS" => read.positions = numbers(value, 366)?,
                "WKST" => read.week_start = weekday_named(value).ok_or(invalid)?,
                _ => {}
            }
        }

        if has_frequency { Ok(read) } else { Err(invalid) }
    }

    pub fn to_text(&self) -> String {
        let mut text = format!("FREQ={}", self.frequency.name());
        if self.interval != 1 {
            let _ = write!(text, ";INTERVAL={}", self.interval);
        }

        if let Some(count) = self.count {
            let _ = write!(text, ";COUNT={count}");
        }

        if let Some(until) = &self.until {
            let _ = write!(text, ";UNTIL={}", until.written());
        }

        let mut list = |name: &str, values: Vec<String>| {
            if !values.is_empty() {
                let _ = write!(text, ";{name}={}", values.join(","));
            }
        };
        list("BYMONTH", self.months.iter().map(u8::to_string).collect());
        list("BYWEEKNO", self.week_numbers.iter().map(i32::to_string).collect());
        list("BYYEARDAY", self.year_days.iter().map(i32::to_string).collect());
        list("BYMONTHDAY", self.month_days.iter().map(i32::to_string).collect());
        let written_day = |(position, day): &(Option<i32>, Weekday)| match position {
            Some(position) => format!("{position}{}", weekday_name(*day)),
            None => weekday_name(*day).to_owned(),
        };
        list("BYDAY", self.weekdays.iter().map(written_day).collect());
        list("BYHOUR", self.hours.iter().map(u8::to_string).collect());
        list("BYMINUTE", self.minutes.iter().map(u8::to_string).collect());
        list("BYSECOND", self.seconds.iter().map(u8::to_string).collect());
        list("BYSETPOS", self.positions.iter().map(i32::to_string).collect());
        if self.week_start != Weekday::Monday {
            let _ = write!(text, ";WKST={}", weekday_name(self.week_start));
        }

        text
    }

    pub fn occurrences(&self, start: PrimitiveDateTime, last: Option<PrimitiveDateTime>) -> Occurrences<'_> {
        Occurrences {
            rule: self.with_defaults(start),
            source: self,
            start,
            last,
            period: 0,
            empty_periods: 0,
            waiting: Vec::new(),
            given: 0,
        }
    }

    fn with_defaults(&self, start: PrimitiveDateTime) -> DayRule {
        let mut months = self.months.clone();
        let mut month_days = self.month_days.clone();
        let mut weekdays = self.weekdays.clone();
        let names_no_day = self.week_numbers.is_empty()
            && self.year_days.is_empty()
            && month_days.is_empty()
            && weekdays.is_empty();
        if names_no_day {
            match self.frequency {
                Frequency::Yearly => {
                    if months.is_empty() {
                        months.push(u8::from(start.month()));
                    }

                    month_days.push(i32::from(start.day()));
                }
                Frequency::Monthly => month_days.push(i32::from(start.day())),
                Frequency::Weekly => weekdays.push((None, start.weekday())),
                Frequency::Daily => {}
            }
        }

        let or_start = |values: &[u8], own: u8| if values.is_empty() { vec![own] } else { values.to_vec() };
        let hours = or_start(&self.hours, start.hour());
        let minutes = or_start(&self.minutes, start.minute());
        let seconds = or_start(&self.seconds, start.second());
        let mut times: Vec<Time> = Vec::new();
        for hour in &hours {
            for minute in &minutes {
                times.extend(seconds.iter().filter_map(|second| Time::from_hms(*hour, *minute, *second).ok()));
            }
        }

        times.sort_unstable();
        times.dedup();
        DayRule { months, month_days, weekdays, times }
    }
}

struct DayRule {
    months: Vec<u8>,
    month_days: Vec<i32>,
    weekdays: Vec<(Option<i32>, Weekday)>,
    times: Vec<Time>,
}

pub struct Occurrences<'r> {
    rule: DayRule,
    source: &'r Recurrence,
    start: PrimitiveDateTime,
    last: Option<PrimitiveDateTime>,
    period: u32,
    empty_periods: usize,
    waiting: Vec<PrimitiveDateTime>,
    given: u32,
}

impl Iterator for Occurrences<'_> {
    type Item = PrimitiveDateTime;

    fn next(&mut self) -> Option<PrimitiveDateTime> {
        if self.source.count.is_some_and(|count| self.given >= count) {
            return None;
        }

        if self.given == 0 {
            self.given = 1;
            return Some(self.start);
        }

        while self.waiting.is_empty() {
            if self.empty_periods > MOST_EMPTY_PERIODS {
                return None;
            }

            let mut found = self.in_period()?;
            found.retain(|at| *at > self.start);
            found.reverse();
            self.empty_periods = if found.is_empty() { self.empty_periods + 1 } else { 0 };
            self.waiting = found;
            self.period += 1;
        }

        let next = self.waiting.pop()?;
        if self.last.is_some_and(|last| next > last) {
            self.empty_periods = usize::MAX;
            self.waiting.clear();
            return None;
        }

        self.given += 1;
        Some(next)
    }
}

impl Occurrences<'_> {
    fn in_period(&self) -> Option<Vec<PrimitiveDateTime>> {
        let steps = self.period.checked_mul(self.source.interval)?;
        let first = self.start.date();
        let (begin, length) = match self.source.frequency {
            Frequency::Yearly => {
                let year = first.year().checked_add(i32::try_from(steps).ok()?)?;
                (Date::from_calendar_date(year, Month::January, 1).ok()?, i64::from(time::util::days_in_year(year)))
            }
            Frequency::Monthly => {
                let months = i64::from(first.year()) * 12 + i64::from(u8::from(first.month()) - 1) + i64::from(steps);
                let year = i32::try_from(months.div_euclid(12)).ok()?;
                let month = Month::try_from(u8::try_from(months.rem_euclid(12)).ok()? + 1).ok()?;
                (Date::from_calendar_date(year, month, 1).ok()?, i64::from(month.length(year)))
            }
            Frequency::Weekly => {
                let begin = start_of_week(first, self.source.week_start)?;
                (begin.checked_add(Duration::weeks(i64::from(steps)))?, 7)
            }
            Frequency::Daily => (first.checked_add(Duration::days(i64::from(steps)))?, 1),
        };
        let days = (0..length).filter_map(|day| begin.checked_add(Duration::days(day))).filter(|day| self.fits(*day));
        let found: Vec<PrimitiveDateTime> =
            days.flat_map(|day| self.rule.times.iter().map(move |time| PrimitiveDateTime::new(day, *time))).collect();
        Some(self.at_positions(found))
    }

    fn at_positions(&self, found: Vec<PrimitiveDateTime>) -> Vec<PrimitiveDateTime> {
        if self.source.positions.is_empty() {
            return found;
        }

        let mut chosen: Vec<PrimitiveDateTime> =
            self.source.positions.iter().filter_map(|position| at_position(&found, *position)).collect();
        chosen.sort_unstable();
        chosen.dedup();
        chosen
    }

    fn fits(&self, day: Date) -> bool {
        let (rule, source) = (&self.rule, self.source);
        let month_length = i32::from(day.month().length(day.year()));
        let year_length = i32::from(time::util::days_in_year(day.year()));
        let is_named = |values: &[i32], value: i32, length: i32| {
            values.is_empty() || values.contains(&value) || values.contains(&(value - length - 1))
        };
        (rule.months.is_empty() || rule.months.contains(&u8::from(day.month())))
            && is_named(&rule.month_days, i32::from(day.day()), month_length)
            && is_named(&source.year_days, i32::from(day.ordinal()), year_length)
            && (source.week_numbers.is_empty() || self.is_in_named_week(day))
            && (rule.weekdays.is_empty() || rule.weekdays.iter().any(|named| self.is_named_weekday(day, *named)))
    }

    fn is_named_weekday(&self, day: Date, (position, weekday): (Option<i32>, Weekday)) -> bool {
        if day.weekday() != weekday {
            return false;
        }

        let Some(position) = position else {
            return true;
        };
        let is_in_month = match self.source.frequency {
            Frequency::Monthly => true,
            Frequency::Yearly => !self.source.months.is_empty(),
            Frequency::Weekly | Frequency::Daily => return true,
        };
        let (index, length) = if is_in_month {
            (i32::from(day.day()), i32::from(day.month().length(day.year())))
        } else {
            (i32::from(day.ordinal()), i32::from(time::util::days_in_year(day.year())))
        };
        let from_start = (index - 1) / 7 + 1;
        let from_end = -((length - index) / 7 + 1);
        position == from_start || position == from_end
    }

    fn is_in_named_week(&self, day: Date) -> bool {
        let week_start = self.source.week_start;
        let Some((year, number)) = week_of(day, week_start) else {
            return false;
        };
        let last = Date::from_calendar_date(year, Month::December, 28).ok().and_then(|day| week_of(day, week_start));
        let weeks = last.map_or(52, |(_, number)| number);
        year == day.year()
            && (self.source.week_numbers.contains(&number) || self.source.week_numbers.contains(&(number - weeks - 1)))
    }
}

impl Frequency {
    pub fn name(self) -> &'static str {
        match self {
            Self::Daily => "DAILY",
            Self::Weekly => "WEEKLY",
            Self::Monthly => "MONTHLY",
            Self::Yearly => "YEARLY",
        }
    }

    fn named(name: &str) -> Option<Self> {
        let all = [Self::Daily, Self::Weekly, Self::Monthly, Self::Yearly];
        all.into_iter().find(|frequency| frequency.name().eq_ignore_ascii_case(name.trim()))
    }
}

fn at_position(found: &[PrimitiveDateTime], position: i32) -> Option<PrimitiveDateTime> {
    let index = usize::try_from(position.unsigned_abs()).ok()?.checked_sub(1)?;
    if position > 0 { found.get(index).copied() } else { found.iter().rev().nth(index).copied() }
}

fn start_of_week(day: Date, week_start: Weekday) -> Option<Date> {
    let after_start = (i64::from(day.weekday().number_days_from_monday()) + 7
        - i64::from(week_start.number_days_from_monday()))
        % 7;
    day.checked_sub(Duration::days(after_start))
}

fn week_of(day: Date, week_start: Weekday) -> Option<(i32, i32)> {
    let begin = start_of_week(day, week_start)?;
    let middle = begin.checked_add(Duration::days(3))?;
    Some((middle.year(), (i32::from(middle.ordinal()) - 1) / 7 + 1))
}

fn numbers(value: &str, most: i32) -> Result<Vec<i32>, CalendarError> {
    let read = |number: &str| number.trim().parse::<i32>().ok().filter(|n| *n != 0 && n.abs() <= most);
    let numbers: Option<Vec<i32>> = value.split(',').take(MOST_NUMBERS).map(read).collect();
    numbers.ok_or(CalendarError::InvalidRecurrence)
}

fn small_numbers(value: &str, least: u8, most: u8) -> Result<Vec<u8>, CalendarError> {
    let read = |number: &str| number.trim().parse::<u8>().ok().filter(|n| (least..=most).contains(n));
    let numbers: Option<Vec<u8>> = value.split(',').take(MOST_NUMBERS).map(read).collect();
    numbers.ok_or(CalendarError::InvalidRecurrence)
}

fn weekdays(value: &str) -> Result<Vec<(Option<i32>, Weekday)>, CalendarError> {
    let read = |day: &str| {
        let day = day.trim();
        let (position, name) = day.split_at_checked(day.len().checked_sub(2)?)?;
        let position = match position {
            "" => None,
            position => Some(position.parse::<i32>().ok().filter(|n| *n != 0 && n.abs() <= 53)?),
        };
        Some((position, weekday_named(name)?))
    };
    let days: Option<Vec<_>> = value.split(',').take(MOST_NUMBERS).map(read).collect();
    days.ok_or(CalendarError::InvalidRecurrence)
}

const WEEKDAYS: [(&str, Weekday); 7] = [
    ("MO", Weekday::Monday),
    ("TU", Weekday::Tuesday),
    ("WE", Weekday::Wednesday),
    ("TH", Weekday::Thursday),
    ("FR", Weekday::Friday),
    ("SA", Weekday::Saturday),
    ("SU", Weekday::Sunday),
];

fn weekday_named(name: &str) -> Option<Weekday> {
    WEEKDAYS.iter().find(|(known, _)| known.eq_ignore_ascii_case(name.trim())).map(|(_, day)| *day)
}

fn weekday_name(day: Weekday) -> &'static str {
    WEEKDAYS.iter().find(|(_, known)| *known == day).map_or("MO", |(name, _)| name)
}
