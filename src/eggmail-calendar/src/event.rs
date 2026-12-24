use std::collections::HashMap;

use time::{Duration, OffsetDateTime};

use crate::CalendarError;
use crate::component::Component;
use crate::content_line::ContentLine;
use crate::event_time::{EventTime, in_utc, parse_duration};
use crate::recurrence::Recurrence;
use crate::zone::Zone;

const MOST_EVENTS: usize = 2_000;
const MOST_ATTENDEES: usize = 1_000;
const PRODUCT: &str = "-//EggMail//EggMail//EN";
const DAY: Duration = Duration::days(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EventStatus {
    #[default]
    Confirmed,
    Tentative,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Answer {
    #[default]
    Waiting,
    Accepted,
    Tentative,
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Party {
    pub name: Option<String>,
    pub address: String,
    pub answer: Answer,
    pub is_optional: bool,
    pub is_asked_to_answer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub uid: String,
    pub sequence: i64,
    pub recurrence_id: Option<EventTime>,
    pub start: EventTime,
    pub end: EventTime,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
    pub status: EventStatus,
    pub is_free: bool,
    pub is_private: bool,
    pub recurrence: Option<Recurrence>,
    pub has_unknown_recurrence: bool,
    pub additions: Vec<EventTime>,
    pub exceptions: Vec<EventTime>,
    pub organizer: Option<Party>,
    pub attendees: Vec<Party>,
    pub reminders: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub starts_at: OffsetDateTime,
    pub ends_at: OffsetDateTime,
    pub event: usize,
    pub recurrence_id: Option<EventTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarObject {
    pub component: Component,
    pub events: Vec<Event>,
    zones: HashMap<String, Zone>,
}

impl Answer {
    pub fn name(self) -> &'static str {
        match self {
            Self::Waiting => "NEEDS-ACTION",
            Self::Accepted => "ACCEPTED",
            Self::Tentative => "TENTATIVE",
            Self::Declined => "DECLINED",
        }
    }

    pub fn named(name: &str) -> Self {
        let known = [Self::Accepted, Self::Tentative, Self::Declined];
        known.into_iter().find(|answer| answer.name().eq_ignore_ascii_case(name.trim())).unwrap_or_default()
    }
}

impl EventStatus {
    fn name(self) -> &'static str {
        match self {
            Self::Confirmed => "CONFIRMED",
            Self::Tentative => "TENTATIVE",
            Self::Cancelled => "CANCELLED",
        }
    }

    fn named(name: &str) -> Self {
        let known = [Self::Tentative, Self::Cancelled];
        known.into_iter().find(|status| status.name().eq_ignore_ascii_case(name.trim())).unwrap_or_default()
    }
}

impl Party {
    pub fn new(address: &str, name: Option<&str>) -> Self {
        Self {
            name: name.map(str::to_owned),
            address: address.to_owned(),
            answer: Answer::Waiting,
            is_optional: false,
            is_asked_to_answer: true,
        }
    }

    pub(crate) fn of_line(line: &ContentLine) -> Option<Self> {
        let address = address_in(line)?;
        Some(Self {
            name: line.parameter("CN").map(str::to_owned).filter(|name| !name.trim().is_empty()),
            address,
            answer: line.parameter("PARTSTAT").map(Answer::named).unwrap_or_default(),
            is_optional: line.parameter("ROLE").is_some_and(|role| !role.eq_ignore_ascii_case("REQ-PARTICIPANT")),
            is_asked_to_answer: line.parameter("RSVP").is_some_and(|rsvp| rsvp.eq_ignore_ascii_case("TRUE")),
        })
    }

    pub fn is(&self, address: &str) -> bool {
        self.address.eq_ignore_ascii_case(address)
    }

    fn to_line(&self, name: &str) -> ContentLine {
        let mut line = ContentLine::new(name, format!("mailto:{}", self.address));
        line.set_parameter("CN", self.name.as_deref());
        if name == "ATTENDEE" {
            line.set_parameter("ROLE", Some(if self.is_optional { "OPT-PARTICIPANT" } else { "REQ-PARTICIPANT" }));
            line.set_parameter("PARTSTAT", Some(self.answer.name()));
            line.set_parameter("RSVP", self.is_asked_to_answer.then_some("TRUE"));
        }

        line
    }
}

pub(crate) fn address_in(line: &ContentLine) -> Option<String> {
    let value = line.value.trim();
    let start = value.get(.."mailto:".len()).filter(|start| start.eq_ignore_ascii_case("mailto:"));
    let address = match start {
        Some(start) => value[start.len()..].trim(),
        None => line.parameter("EMAIL").unwrap_or(value).trim(),
    };
    address.contains('@').then(|| address.to_owned())
}

impl Event {
    pub fn new(uid: &str, start: EventTime, end: EventTime) -> Self {
        Self {
            uid: uid.to_owned(),
            sequence: 0,
            recurrence_id: None,
            start,
            end,
            summary: None,
            description: None,
            location: None,
            url: None,
            status: EventStatus::Confirmed,
            is_free: false,
            is_private: false,
            recurrence: None,
            has_unknown_recurrence: false,
            additions: Vec::new(),
            exceptions: Vec::new(),
            organizer: None,
            attendees: Vec::new(),
            reminders: Vec::new(),
        }
    }

    pub fn of_component(component: &Component) -> Result<Self, CalendarError> {
        let uid = component.text_of("UID").ok_or(CalendarError::MissingUid)?;
        let start = EventTime::of_line(component.first("DTSTART").ok_or(CalendarError::MissingStart)?)?;
        let end = end_of(component, &start)?;
        let times = |name: &str| -> Result<Vec<EventTime>, CalendarError> {
            let lists: Result<Vec<_>, _> = component.all(name).map(EventTime::all_of_line).collect();
            Ok(lists?.concat())
        };
        let rule = component.first("RRULE").map(|line| Recurrence::parse(&line.value));
        let has_unknown_recurrence = matches!(rule, Some(Err(_)));
        Ok(Self {
            uid,
            sequence: component.first("SEQUENCE").and_then(|line| line.value.trim().parse().ok()).unwrap_or(0),
            recurrence_id: component.first("RECURRENCE-ID").map(EventTime::of_line).transpose()?,
            end,
            start,
            summary: component.text_of("SUMMARY"),
            description: component.text_of("DESCRIPTION"),
            location: component.text_of("LOCATION"),
            url: component.first("URL").map(|line| line.value.clone()),
            status: component.first("STATUS").map(|line| EventStatus::named(&line.value)).unwrap_or_default(),
            is_free: component.first("TRANSP").is_some_and(|line| line.value.eq_ignore_ascii_case("TRANSPARENT")),
            is_private: component.first("CLASS").is_some_and(|line| !line.value.eq_ignore_ascii_case("PUBLIC")),
            recurrence: rule.and_then(Result::ok),
            has_unknown_recurrence,
            additions: times("RDATE")?,
            exceptions: times("EXDATE")?,
            organizer: component.first("ORGANIZER").and_then(Party::of_line),
            attendees: component.all("ATTENDEE").take(MOST_ATTENDEES).filter_map(Party::of_line).collect(),
            reminders: component.children.iter().filter_map(reminder_in).collect(),
        })
    }

    pub fn write_to(&self, component: &mut Component, now: OffsetDateTime) {
        component.set_text("UID", Some(&self.uid));
        component.set(ContentLine::new("DTSTAMP", EventTime::Utc(now).written()));
        component.set(ContentLine::new("LAST-MODIFIED", EventTime::Utc(now).written()));
        component.set(ContentLine::new("SEQUENCE", self.sequence.to_string()));
        component.set(self.start.to_line("DTSTART"));
        component.remove("DURATION");
        component.set(self.end.to_line("DTEND"));
        component.set_text("SUMMARY", self.summary.as_deref());
        component.set_text("DESCRIPTION", self.description.as_deref());
        component.set_text("LOCATION", self.location.as_deref());
        component.remove("X-ALT-DESC");
        component.remove("URL");
        component.lines.extend(self.url.as_ref().map(|url| ContentLine::new("URL", url.as_str())));
        component.set(ContentLine::new("STATUS", self.status.name()));
        component.set(ContentLine::new("TRANSP", if self.is_free { "TRANSPARENT" } else { "OPAQUE" }));
        component.set(ContentLine::new("CLASS", if self.is_private { "PRIVATE" } else { "PUBLIC" }));
        for name in ["RECURRENCE-ID", "EXDATE", "RDATE", "ORGANIZER", "ATTENDEE"] {
            component.remove(name);
        }

        component.lines.extend(self.recurrence_id.as_ref().map(|id| id.to_line("RECURRENCE-ID")));
        if !self.has_unknown_recurrence {
            component.remove("RRULE");
            component.lines.extend(self.recurrence.as_ref().map(|rule| ContentLine::new("RRULE", rule.to_text())));
        }

        component.lines.extend(self.exceptions.iter().map(|time| time.to_line("EXDATE")));
        component.lines.extend(self.additions.iter().map(|time| time.to_line("RDATE")));
        component.lines.extend(self.organizer.as_ref().map(|organizer| organizer.to_line("ORGANIZER")));
        component.lines.extend(self.attendees.iter().map(|attendee| attendee.to_line("ATTENDEE")));
        component.children.retain(|child| child.name != "VALARM" || reminder_in(child).is_none());
        component.children.extend(self.reminders.iter().map(|minutes| reminder(*minutes, self.summary.as_deref())));
    }

    pub fn is_repeating(&self) -> bool {
        self.recurrence.is_some() || !self.additions.is_empty()
    }
}

fn end_of(component: &Component, start: &EventTime) -> Result<EventTime, CalendarError> {
    if let Some(line) = component.first("DTEND") {
        let end = EventTime::of_line(line)?;
        return Ok(if end.is_date() == start.is_date() { end } else { start.clone() });
    }

    let length = match component.first("DURATION") {
        Some(line) => parse_duration(&line.value).ok_or(CalendarError::InvalidTime)?.max(Duration::ZERO),
        None if start.is_date() => DAY,
        None => Duration::ZERO,
    };
    start.local().checked_add(length).map(|end| start.moved_to(end)).ok_or(CalendarError::InvalidTime)
}

fn reminder_in(alarm: &Component) -> Option<i64> {
    let trigger = alarm.first("TRIGGER").filter(|_| alarm.name == "VALARM")?;
    if trigger.parameter("RELATED").is_some_and(|related| related.eq_ignore_ascii_case("END")) {
        return None;
    }

    parse_duration(&trigger.value).map(|before| -before.whole_minutes())
}

fn reminder(minutes: i64, summary: Option<&str>) -> Component {
    let sign = if minutes < 0 { "" } else { "-" };
    let mut alarm = Component::new("VALARM");
    alarm.lines.push(ContentLine::new("ACTION", "DISPLAY"));
    alarm.lines.push(ContentLine::new("TRIGGER", format!("{sign}PT{}M", minutes.unsigned_abs())));
    alarm.set_text("DESCRIPTION", Some(summary.unwrap_or("Reminder")));
    alarm
}

impl CalendarObject {
    pub fn parse(text: &str) -> Result<Self, CalendarError> {
        Self::of_component(Component::parse(text, "VCALENDAR")?)
    }

    pub fn of_component(component: Component) -> Result<Self, CalendarError> {
        let events: Result<Vec<Event>, CalendarError> = component
            .children
            .iter()
            .filter(|child| child.name == "VEVENT")
            .take(MOST_EVENTS)
            .map(Event::of_component)
            .collect();
        let events = events?;
        if events.is_empty() {
            return Err(CalendarError::NoEvent);
        }

        let mut zones: HashMap<String, Zone> = HashMap::new();
        for zone in component.children.iter().filter(|child| child.name == "VTIMEZONE").filter_map(Zone::of_component) {
            zones.insert(zone.id().to_owned(), zone);
        }

        for name in events.iter().flat_map(|event| [event.start.zone(), event.end.zone()]).flatten() {
            if !zones.contains_key(name)
                && let Some(zone) = Zone::named(name)
            {
                zones.insert(name.to_owned(), zone);
            }
        }

        Ok(Self { component, events, zones })
    }

    pub fn of_event(event: &Event, now: OffsetDateTime) -> Result<Self, CalendarError> {
        let mut component = Component::new("VCALENDAR");
        component.lines.push(ContentLine::new("VERSION", "2.0"));
        component.lines.push(ContentLine::new("PRODID", PRODUCT));
        component.lines.push(ContentLine::new("CALSCALE", "GREGORIAN"));
        let mut written = Component::new("VEVENT");
        event.write_to(&mut written, now);
        component.children.push(written);
        add_missing_zones(&mut component, event);
        Self::of_component(component)
    }

    pub fn replacing(&self, event: &Event, now: OffsetDateTime) -> Result<Self, CalendarError> {
        let mut component = self.component.clone();
        let is_same = |child: &Component| {
            child.name == "VEVENT"
                && Event::of_component(child).is_ok_and(|known| known.recurrence_id == event.recurrence_id)
        };
        match component.children.iter_mut().find(|child| is_same(child)) {
            Some(known) => event.write_to(known, now),
            None => {
                let mut written = Component::new("VEVENT");
                event.write_to(&mut written, now);
                component.children.push(written);
            }
        }

        add_missing_zones(&mut component, event);
        Self::of_component(component)
    }

    pub fn stamp(&self) -> Option<&str> {
        let events = self.component.children.iter().filter(|child| child.name == "VEVENT");
        events.filter_map(|event| event.first("DTSTAMP").map(|line| line.value.as_str())).max()
    }

    pub fn stamped_like(&self, known: &Self) -> Result<Self, CalendarError> {
        let Some(stamp) = known.stamp() else {
            return Ok(self.clone());
        };
        let mut component = self.component.clone();
        for event in component.children.iter_mut().filter(|child| child.name == "VEVENT") {
            event.set(ContentLine::new("DTSTAMP", stamp));
        }

        Self::of_component(component)
    }

    pub fn without_overrides(&self) -> Result<Self, CalendarError> {
        let mut component = self.component.clone();
        component.children.retain(|child| child.name != "VEVENT" || child.first("RECURRENCE-ID").is_none());
        Self::of_component(component)
    }

    pub fn to_text(&self) -> String {
        self.component.to_text()
    }

    pub fn method(&self) -> Option<String> {
        self.component.first("METHOD").map(|line| line.value.trim().to_ascii_uppercase())
    }

    pub fn main(&self) -> &Event {
        self.events.iter().find(|event| event.recurrence_id.is_none()).unwrap_or(&self.events[0])
    }

    pub fn override_of(&self, id: &EventTime) -> Option<&Event> {
        let wanted = self.instant_of(id);
        self.events
            .iter()
            .find(|event| event.recurrence_id.as_ref().is_some_and(|known| self.instant_of(known) == wanted))
    }

    pub fn instant_of(&self, time: &EventTime) -> OffsetDateTime {
        let zone = time.zone().and_then(|name| self.zones.get(name)).cloned().unwrap_or_else(Zone::utc);
        time.to_utc(&zone)
    }

    pub fn like_start(&self, id: &EventTime) -> EventTime {
        let start = &self.main().start;
        match start {
            EventTime::Date(_) => EventTime::Date(id.local().date()),
            EventTime::Utc(_) => EventTime::Utc(self.instant_of(id)),
            EventTime::Local { zone, .. } => {
                let known = zone.as_ref().and_then(|name| self.zones.get(name)).cloned().unwrap_or_else(Zone::utc);
                start.moved_to(known.to_local(self.instant_of(id)))
            }
        }
    }

    pub fn occurrence(&self, key: &str) -> Option<EventTime> {
        let id = EventTime::parse(key, self.main().start.zone())?;
        let at = self.instant_of(&id);
        let found = self
            .instances(at, at.saturating_add(DAY), MOST_EVENTS)
            .into_iter()
            .filter_map(|instance| instance.recurrence_id);
        let is_known = found.chain(self.events.iter().filter_map(|event| event.recurrence_id.clone()));
        let mut known = is_known.filter(|known| self.instant_of(known) == at);
        known.next().map(|_| id)
    }

    pub fn by_uid(&self) -> Vec<Self> {
        let mut uids: Vec<&str> = self.events.iter().map(|event| event.uid.as_str()).collect();
        uids.sort_unstable();
        uids.dedup();
        let of_uid = |uid: &str| {
            let mut component = self.component.clone();
            component.children.retain(|child| match child.name.as_str() {
                "VEVENT" => child.text_of("UID").as_deref() == Some(uid),
                name => name == "VTIMEZONE",
            });
            component.remove("METHOD");
            Self::of_component(component).ok()
        };
        uids.into_iter().filter_map(of_uid).collect()
    }

    pub fn instances(&self, from: OffsetDateTime, to: OffsetDateTime, most: usize) -> Vec<Instance> {
        let mut instances = Vec::new();
        for (index, event) in self.events.iter().enumerate() {
            if event.recurrence_id.is_some() || !event.is_repeating() {
                let instance = Instance {
                    starts_at: self.instant_of(&event.start),
                    ends_at: self.instant_of(&event.end),
                    event: index,
                    recurrence_id: event.recurrence_id.clone(),
                };
                instances.push(instance);
            } else {
                self.add_repetitions(index, event, (from, to), most, &mut instances);
            }
        }

        instances.retain(|instance| overlaps(instance, from, to));
        instances.sort_by_key(|instance| (instance.starts_at, instance.event));
        instances.truncate(most);
        instances
    }

    fn add_repetitions(
        &self,
        index: usize,
        event: &Event,
        (from, to): (OffsetDateTime, OffsetDateTime),
        most: usize,
        instances: &mut Vec<Instance>,
    ) {
        let length = (self.instant_of(&event.end) - self.instant_of(&event.start)).max(Duration::ZERO);
        let zone = event.start.zone().and_then(|name| self.zones.get(name)).cloned().unwrap_or_else(Zone::utc);
        let excluded: Vec<OffsetDateTime> = event.exceptions.iter().map(|time| self.instant_of(time)).collect();
        let overridden: Vec<OffsetDateTime> = self
            .events
            .iter()
            .filter(|other| other.uid == event.uid)
            .filter_map(|other| other.recurrence_id.as_ref().map(|id| self.instant_of(id)))
            .collect();
        let latest = zone.to_local(to.saturating_add(DAY));
        let repeated: Box<dyn Iterator<Item = EventTime> + '_> = match &event.recurrence {
            Some(rule) => {
                let until = rule.until.as_ref().map(|until| match until {
                    EventTime::Utc(at) if !event.start.is_date() => match &event.start {
                        EventTime::Utc(_) => in_utc(*at),
                        _ => zone.to_local(*at),
                    },
                    EventTime::Date(date) if !event.start.is_date() => {
                        date.midnight().saturating_add(DAY - Duration::SECOND)
                    }
                    until => until.local(),
                });
                let last = until.map_or(latest, |until| until.min(latest));
                let earliest = zone.to_local(from.saturating_sub(DAY).saturating_sub(length));
                let found = rule.occurrences(event.start.local(), Some(last));
                Box::new(found.filter(move |local| *local >= earliest).map(|local| event.start.moved_to(local)))
            }
            None => Box::new(std::iter::once(event.start.clone())),
        };
        let to_instance = |start: EventTime| {
            let starts_at = self.instant_of(&start);
            Instance { starts_at, ends_at: starts_at.saturating_add(length), event: index, recurrence_id: Some(start) }
        };
        let is_shown = |instance: &Instance| {
            overlaps(instance, from, to)
                && !excluded.contains(&instance.starts_at)
                && !overridden.contains(&instance.starts_at)
        };
        let mut shown: Vec<Instance> = repeated.map(to_instance).filter(is_shown).take(most).collect();
        shown.dedup_by_key(|instance| instance.starts_at);
        for added in event.additions.iter().cloned().map(to_instance).filter(is_shown) {
            if shown.iter().all(|known| known.starts_at != added.starts_at) {
                shown.push(added);
            }
        }

        instances.extend(shown);
    }

    pub fn span(&self) -> (OffsetDateTime, Option<OffsetDateTime>) {
        let starts = self.events.iter().map(|event| self.instant_of(&event.start)).min();
        let is_open = |event: &Event| match &event.recurrence {
            Some(rule) => rule.count.is_none() && rule.until.is_none(),
            None => false,
        };
        let starts_at = starts.unwrap_or(OffsetDateTime::UNIX_EPOCH);
        if self.events.iter().any(is_open) {
            return (starts_at, None);
        }

        let far = OffsetDateTime::UNIX_EPOCH + Duration::days(200 * 365);
        let ends = self.instances(starts_at, far, MOST_EVENTS).iter().map(|instance| instance.ends_at).max();
        (starts_at, ends.or(Some(starts_at)))
    }
}

fn overlaps(instance: &Instance, from: OffsetDateTime, to: OffsetDateTime) -> bool {
    let is_moment = instance.starts_at >= instance.ends_at;
    instance.starts_at < to && (instance.ends_at > from || (is_moment && instance.starts_at >= from))
}

fn add_missing_zones(component: &mut Component, event: &Event) {
    let mut named: Vec<&str> = [event.start.zone(), event.end.zone()].into_iter().flatten().collect();
    named.sort_unstable();
    named.dedup();
    for name in named {
        let is_there = component
            .children
            .iter()
            .any(|child| child.name == "VTIMEZONE" && child.text_of("TZID").as_deref() == Some(name));
        if !is_there && let Some(zone) = Zone::named(name) {
            let mut written = zone.to_component();
            written.set(ContentLine::new("TZID", name));
            component.children.insert(0, written);
        }
    }
}
