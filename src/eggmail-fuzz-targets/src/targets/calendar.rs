use eggmail_calendar::{CalendarObject, Card, Component, Recurrence};
use time::{Duration, OffsetDateTime};

use crate::text::utf8_or_latin1;

const START_OF_2026: i64 = 1_767_225_600;
const MOST_INSTANCES: usize = 50;

pub(crate) fn run(input: &[u8]) {
    let text = utf8_or_latin1(input);
    if let Ok(components) = Component::parse_all(&text) {
        let written: String = components.iter().map(Component::to_text).collect();
        let again = Component::parse_all(&written).map(|read| read.iter().map(Component::to_text).collect::<String>());
        assert_eq!(again.as_deref(), Ok(written.as_str()), "what was written reads back differently");
    }

    if let Ok(object) = CalendarObject::parse(&text) {
        check_object(&object);
    }

    if let Ok((card, _)) = Card::parse(&text) {
        assert!(Card::of_component(&card.to_component()).is_ok(), "a written card is no card");
        let _ = card.search_text();
    }

    if let Ok(rule) = Recurrence::parse(&text) {
        let written = rule.to_text();
        assert_eq!(Recurrence::parse(&written).as_ref(), Ok(&rule), "{written} is another rule");
    }
}

fn check_object(object: &CalendarObject) {
    let from = OffsetDateTime::from_unix_timestamp(START_OF_2026).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let instances = object.instances(from, from + Duration::days(370), MOST_INSTANCES);
    assert!(instances.len() <= MOST_INSTANCES, "too many instances");
    assert!(instances.is_sorted_by_key(|instance| instance.starts_at), "the instances are out of order");
    let _ = object.span();
    let _ = object.method();
    assert!(!object.by_uid().is_empty(), "an event belongs to no object");
}
