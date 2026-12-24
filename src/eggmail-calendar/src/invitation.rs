use time::OffsetDateTime;

use crate::CalendarError;
use crate::component::Component;
use crate::content_line::ContentLine;
use crate::event::{Answer, CalendarObject, Event, EventStatus, Party};
use crate::event_time::EventTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Publish,
    Request,
    Reply,
    Cancel,
}

impl Method {
    pub fn of(object: &CalendarObject) -> Self {
        match object.method().as_deref() {
            Some("REQUEST") => Self::Request,
            Some("REPLY") => Self::Reply,
            Some("CANCEL") => Self::Cancel,
            _ => Self::Publish,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Publish => "PUBLISH",
            Self::Request => "REQUEST",
            Self::Reply => "REPLY",
            Self::Cancel => "CANCEL",
        }
    }
}

pub fn message_for(object: &CalendarObject, method: Method) -> Component {
    let mut component = object.component.clone();
    component.remove("METHOD");
    component.lines.push(ContentLine::new("METHOD", method.name()));
    for event in component.children.iter_mut().filter(|child| child.name == "VEVENT") {
        event.children.retain(|child| child.name != "VALARM");
    }

    component
}

pub fn without_method(object: &CalendarObject) -> Result<CalendarObject, CalendarError> {
    let mut component = object.component.clone();
    component.remove("METHOD");
    CalendarObject::of_component(component)
}

pub fn reply(
    invitation: &CalendarObject,
    attendee: &Party,
    answer: Answer,
    now: OffsetDateTime,
) -> Result<CalendarObject, CalendarError> {
    let main = invitation.main();
    let answering = Party { answer, is_asked_to_answer: false, ..attendee.clone() };
    let event = Event {
        attendees: vec![answering],
        description: None,
        url: None,
        reminders: Vec::new(),
        exceptions: Vec::new(),
        additions: Vec::new(),
        ..main.clone()
    };
    let mut object = CalendarObject::of_event(&event, now)?;
    object.component.lines.push(ContentLine::new("METHOD", Method::Reply.name()));
    Ok(object)
}

pub fn cancelled(object: &CalendarObject, now: OffsetDateTime) -> Result<CalendarObject, CalendarError> {
    let mut changed = object.clone();
    for event in &object.events {
        let event = Event { status: EventStatus::Cancelled, sequence: event.sequence + 1, ..event.clone() };
        changed = changed.replacing(&event, now)?;
    }

    Ok(changed)
}

pub fn with_answer(
    object: &CalendarObject,
    address: &str,
    answer: Answer,
    now: OffsetDateTime,
) -> Result<Option<CalendarObject>, CalendarError> {
    with_answer_to(object, None, address, answer, now)
}

pub fn with_reply(
    object: &CalendarObject,
    reply: &CalendarObject,
    now: OffsetDateTime,
) -> Result<Option<CalendarObject>, CalendarError> {
    let answered = reply.main();
    let known = object.main();
    if answered.uid != known.uid || answered.sequence < known.sequence {
        return Ok(None);
    }

    let mut changed = None;
    for attendee in &answered.attendees {
        let current = changed.as_ref().unwrap_or(object);
        let id = answered.recurrence_id.as_ref();
        let next = with_answer_to(current, id, &attendee.address, attendee.answer, now)?;
        changed = next.or(changed);
    }

    Ok(changed)
}

fn with_answer_to(
    object: &CalendarObject,
    id: Option<&EventTime>,
    address: &str,
    answer: Answer,
    now: OffsetDateTime,
) -> Result<Option<CalendarObject>, CalendarError> {
    let main = object.main();
    let events: Vec<Event> = match id {
        None => object.events.clone(),
        Some(id) => {
            let of_day = Event {
                recurrence_id: Some(id.clone()),
                start: id.clone(),
                end: id.moved_to(id.local().saturating_add(main.end.local() - main.start.local())),
                recurrence: None,
                exceptions: Vec::new(),
                additions: Vec::new(),
                ..main.clone()
            };
            vec![object.override_of(id).cloned().unwrap_or(of_day)]
        }
    };
    let mut changed: Option<CalendarObject> = None;
    for mut event in events {
        let Some(attendee) = event.attendees.iter_mut().find(|attendee| attendee.is(address)) else {
            continue;
        };
        attendee.answer = answer;
        attendee.is_asked_to_answer &= answer == Answer::Waiting;
        changed = Some(changed.as_ref().unwrap_or(object).replacing(&event, now)?);
    }

    Ok(changed)
}

pub fn is_newer(update: &CalendarObject, known: &CalendarObject) -> bool {
    let stamp = |object: &CalendarObject| {
        let events = object.component.children.iter().filter(|child| child.name == "VEVENT");
        events.filter_map(|event| event.first("DTSTAMP").map(|line| line.value.clone())).max()
    };
    (update.main().sequence, stamp(update)) >= (known.main().sequence, stamp(known))
}

pub fn merged(
    known: &CalendarObject,
    update: &CalendarObject,
    now: OffsetDateTime,
) -> Result<CalendarObject, CalendarError> {
    let is_single = update.events.iter().all(|event| event.recurrence_id.is_some());
    if !is_single {
        return without_method(update);
    }

    let mut merged = known.clone();
    for event in &update.events {
        merged = merged.replacing(event, now)?;
    }

    Ok(merged)
}

pub fn without_cancelled(
    known: &CalendarObject,
    cancel: &CalendarObject,
    now: OffsetDateTime,
) -> Result<Option<CalendarObject>, CalendarError> {
    let ids: Vec<&EventTime> = cancel.events.iter().filter_map(|event| event.recurrence_id.as_ref()).collect();
    if ids.len() < cancel.events.len() {
        return Ok(None);
    }

    let mut component = known.component.clone();
    let is_cancelled = |child: &Component| {
        let id = child.first("RECURRENCE-ID").and_then(|line| EventTime::of_line(line).ok());
        id.is_some_and(|id| ids.iter().any(|cancelled| known.instant_of(cancelled) == known.instant_of(&id)))
    };
    component.children.retain(|child| child.name != "VEVENT" || !is_cancelled(child));
    let object = CalendarObject::of_component(component)?;
    let mut main = object.main().clone();
    main.exceptions.extend(ids.into_iter().cloned());
    object.replacing(&main, now).map(Some)
}
