use time::OffsetDateTime;

use crate::component::Component;
use crate::content_line::ContentLine;
use crate::event::{CalendarObject, EventStatus};
use crate::event_time::EventTime;

const MOST_PERIODS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BusyPeriod {
    pub starts_at: OffsetDateTime,
    pub ends_at: OffsetDateTime,
}

pub fn busy_periods<'o>(
    objects: impl IntoIterator<Item = &'o CalendarObject>,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Vec<BusyPeriod> {
    let mut periods = Vec::new();
    for object in objects {
        for instance in object.instances(from, to, MOST_PERIODS) {
            let event = &object.events[instance.event];
            let blocks = !event.is_free && event.status != EventStatus::Cancelled;
            if blocks && instance.ends_at > instance.starts_at {
                let (starts_at, ends_at) = (instance.starts_at.max(from), instance.ends_at.min(to));
                periods.push(BusyPeriod { starts_at, ends_at });
            }
        }
    }

    merged(periods)
}

fn merged(mut periods: Vec<BusyPeriod>) -> Vec<BusyPeriod> {
    periods.sort_unstable();
    let mut merged: Vec<BusyPeriod> = Vec::new();
    for period in periods {
        match merged.last_mut() {
            Some(last) if period.starts_at <= last.ends_at => last.ends_at = last.ends_at.max(period.ends_at),
            _ => merged.push(period),
        }
    }

    merged
}

pub fn to_component(
    periods: &[BusyPeriod],
    from: OffsetDateTime,
    to: OffsetDateTime,
    now: OffsetDateTime,
) -> Component {
    let written = |at| EventTime::Utc(at).written();
    let mut busy = Component::new("VFREEBUSY");
    busy.lines.push(ContentLine::new("DTSTAMP", written(now)));
    busy.lines.push(ContentLine::new("DTSTART", written(from)));
    busy.lines.push(ContentLine::new("DTEND", written(to)));
    for period in periods {
        let value = format!("{}/{}", written(period.starts_at), written(period.ends_at));
        busy.lines.push(ContentLine::new("FREEBUSY", value).with("FBTYPE", "BUSY"));
    }

    let mut calendar = Component::new("VCALENDAR");
    calendar.lines.push(ContentLine::new("VERSION", "2.0"));
    calendar.lines.push(ContentLine::new("PRODID", "-//EggMail//EggMail//EN"));
    calendar.children.push(busy);
    calendar
}
