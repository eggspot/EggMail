use std::collections::{BTreeSet, HashMap};

use bytes::Bytes;
use eggmail_calendar::free_busy::busy_periods;
use eggmail_calendar::invitation::cancelled;
use eggmail_calendar::{
    Answer as Reply, CalendarObject, Event, EventStatus, EventTime, Frequency, Instance, Party, Recurrence, Zone,
};
use eggmail_core::{EmailAddress, ids, timestamps};
use eggmail_storage::records::{
    Collection, CollectionAccess, CollectionItem, CollectionKind, ItemCondition, VisibleCollection,
};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use super::contacts::{done, refused};
use super::invitation_mail::{Language, Occasion, mailbox_to_write_from, send_about};
use crate::api::BASE_PATH;
use crate::api::answers::{self, Answer, Listing};
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::downloads::Download;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::json::Id;
use crate::api::people::names_of;
use crate::api::text::{is_longer_than, is_name};
use crate::mailboxes::invitations::owners_of;
use crate::mailboxes::own_addresses::OwnAddresses;
use crate::personal_collections::{COLORS, ItemRefusal, MOST_COLLECTIONS, is_hidden, is_private};

const LONGEST_NAME: usize = 100;
const LONGEST_LINE: usize = 500;
const LONGEST_DESCRIPTION: usize = 20_000;
const MOST_ATTENDEES: usize = 200;
const MOST_REMINDERS: usize = 10;
const LONGEST_REMINDER: i64 = 60 * 24 * 366;
const LONGEST_VIEW: Duration = Duration::days(400);
const FARTHEST: Duration = Duration::days(100 * 365);
const MOST_INSTANCES: usize = 5_000;
const INSTANCES_OF_ONE: usize = 1_000;
const MOST_ASKED: usize = 50;
const LONGEST_SEARCH: usize = 200;
const MOST_FOUND: usize = 200;
const LARGEST_IMPORT: usize = 20 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CalendarRequest {
    name: Option<String>,
    color: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CalendarAnswer {
    id: String,
    name: String,
    color: String,
    is_default: bool,
    access: &'static str,
    owner: Option<String>,
    shared_with: usize,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct EventRequest {
    calendar_id: Option<Id>,
    mailbox_id: Option<Id>,
    summary: String,
    description: Option<String>,
    location: Option<String>,
    url: Option<String>,
    start: String,
    end: String,
    time_zone: Option<String>,
    is_free: bool,
    is_private: bool,
    recurrence: Option<String>,
    reminders: Vec<i64>,
    attendees: Vec<AttendeeRequest>,
    sends_invitations: Option<bool>,
    language: Language,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttendeeRequest {
    address: String,
    name: Option<String>,
    #[serde(default)]
    is_optional: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventAnswer {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    calendar_id: Option<String>,
    occurrence: Option<String>,
    uid: String,
    summary: Option<String>,
    description: Option<String>,
    location: Option<String>,
    url: Option<String>,
    start: String,
    end: String,
    time_zone: Option<String>,
    is_all_day: bool,
    starts_at: String,
    ends_at: String,
    is_free: bool,
    is_private: bool,
    is_cancelled: bool,
    recurrence: Option<String>,
    is_repeating: bool,
    reminders: Vec<i64>,
    organizer: Option<PartyAnswer>,
    attendees: Vec<PartyAnswer>,
    is_organizer: bool,
    my_answer: Option<&'static str>,
    may_change: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PartyAnswer {
    name: Option<String>,
    address: String,
    answer: &'static str,
    is_optional: bool,
    is_me: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstanceAnswer {
    event_id: String,
    calendar_id: String,
    occurrence: Option<String>,
    summary: Option<String>,
    location: Option<String>,
    starts_at: String,
    ends_at: String,
    start: String,
    end: String,
    is_all_day: bool,
    is_free: bool,
    is_cancelled: bool,
    is_repeating: bool,
    reminders: Vec<i64>,
    has_attendees: bool,
    is_organizer: bool,
    my_answer: Option<&'static str>,
    is_own: bool,
    is_private: bool,
    may_open: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FreeBusyAnswer {
    address: String,
    is_known: bool,
    busy: Vec<BusyAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BusyAnswer {
    starts_at: String,
    ends_at: String,
}

#[derive(Serialize)]
struct ImportAnswer {
    imported: usize,
    skipped: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    One,
    Following,
}

struct Planned {
    object: CalendarObject,
    event: Event,
    shortened: Option<CalendarObject>,
    day_before: Option<Event>,
}

struct Found {
    item: CollectionItem,
    object: CalendarObject,
    access: CollectionAccess,
}

impl Found {
    fn may_change(&self, me: &Me) -> bool {
        let event = self.object.main();
        self.access.is_own() || (self.access.may_write() && (event.attendees.is_empty() || me.is_organizer(event)))
    }

    fn check_change(&self, me: &Me) -> Result<(), ApiError> {
        if self.may_change(me) {
            return Ok(());
        }

        if !self.access.may_write() {
            return Err(read_only());
        }

        let detail = "Only the person who invited the others changes this event.";
        Err(ApiError::forbidden(detail).reason("organizer_only"))
    }
}

pub async fn list(call: Call) -> Answer {
    let person = call.person().await?;
    let calendars = call.api.collections.visible(person.user_id, CollectionKind::Calendar).await?;
    let first = calendars.first().map(|calendar| calendar.collection.id);
    let names = names_of_owners(&call, &person, &calendars).await?;
    let mut items = Vec::with_capacity(calendars.len());
    for calendar in calendars {
        let shared_with = count_shares(&call, &calendar).await?;
        let owner = names.get(&calendar.collection.user_id).filter(|_| !calendar.access.is_own()).cloned();
        items.push(CalendarAnswer { owner, shared_with, ..calendar_answer(calendar, first) });
    }

    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn names_of_owners(
    call: &Call,
    person: &Person,
    collections: &[VisibleCollection],
) -> Result<HashMap<Uuid, String>, ApiError> {
    if collections.iter().all(|collection| collection.access.is_own()) {
        return Ok(HashMap::new());
    }

    names_of(&call.api, &person.tenant).await
}

pub async fn count_shares(call: &Call, collection: &VisibleCollection) -> Result<usize, ApiError> {
    if !collection.access.is_own() {
        return Ok(0);
    }

    Ok(call.api.storage.config.collection_shares(collection.collection.id).await?.len())
}

pub fn read_only() -> ApiError {
    ApiError::forbidden("It was shared with you for reading only.").reason("read_only")
}

pub async fn create(call: Call) -> Answer {
    let person = call.person().await?;
    let request: CalendarRequest = call.read().await?;
    let known = call.api.collections.all(person.user_id, CollectionKind::Calendar).await?;
    if known.len() >= MOST_COLLECTIONS {
        return Err(ApiError::conflict(format!("At most {MOST_COLLECTIONS} calendars.")).reason("too_many_calendars"));
    }

    let (name, color) = checked_calendar(request)?;
    let name = name.ok_or_else(|| ApiError::invalid("name", "Give the calendar a name."))?;
    let kind = CollectionKind::Calendar;
    let calendar = call.api.collections.create(person.user_id, kind, &name, color).await?;
    let location = format!("{BASE_PATH}/mail/calendars/{}", ids::compact(calendar.id));
    let calendar = VisibleCollection { collection: calendar, access: CollectionAccess::Own };
    answers::created(&location, &calendar_answer(calendar, known.first().map(|first| first.id)))
}

pub async fn change(call: Call) -> Answer {
    let person = call.person().await?;
    let mut calendar = own_calendar_of(&call, &person).await?;
    let request: CalendarRequest = call.read().await?;
    let (name, color) = checked_calendar(request)?;
    calendar.collection.name = name.unwrap_or(calendar.collection.name);
    calendar.collection.color = color.or(calendar.collection.color);
    call.api.storage.config.set_collection(&calendar.collection).await?;
    let all = call.api.collections.all(person.user_id, CollectionKind::Calendar).await?;
    let shared_with = count_shares(&call, &calendar).await?;
    let answer = calendar_answer(calendar, all.first().map(|first| first.id));
    answers::ok(&CalendarAnswer { shared_with, ..answer })
}

pub async fn remove(call: Call) -> Answer {
    let person = call.person().await?;
    let calendar = own_calendar_of(&call, &person).await?;
    call.api.storage.config.delete_collection(person.user_id, calendar.collection.id).await?;
    answers::no_content()
}

pub async fn import(call: Call) -> Answer {
    let person = call.person().await?;
    let calendar = writable_calendar_of(&call, &person, call.path_id("calendarId")).await?;
    let content = call.read_bytes(LARGEST_IMPORT).await?;
    let read = CalendarObject::parse(&String::from_utf8_lossy(&content));
    let object = read.map_err(|error| {
        ApiError::invalid("$", format!("This is no calendar file (.ics) that can be read: {error}."))
    })?;
    let (mut imported, mut skipped) = (0, 0);
    for object in object.by_uid() {
        match call.api.collections.save_event(calendar.id, None, &object, ItemCondition::IfNew).await? {
            Ok(_) => imported += 1,
            Err(ItemRefusal::TooMany) => return Err(refused(ItemRefusal::TooMany)),
            Err(_) => skipped += 1,
        }
    }

    answers::ok(&ImportAnswer { imported, skipped })
}

pub async fn export(call: Call) -> Answer {
    let person = call.person().await?;
    let calendar = calendar_of(&call, &person, call.path_id("calendarId")).await?;
    let mut items = call.api.storage.config.collection_items(calendar.collection.id).await?;
    items.retain(|item| !is_hidden(item, calendar.access));
    let mut whole: Option<eggmail_calendar::Component> = None;
    for object in items.iter().filter_map(|item| CalendarObject::parse(&item.content).ok()) {
        match &mut whole {
            None => whole = Some(object.component),
            Some(whole) => {
                let is_new = |child: &eggmail_calendar::Component| {
                    child.name != "VTIMEZONE"
                        || !whole.children.iter().any(|known| known.text_of("TZID") == child.text_of("TZID"))
                };
                let new: Vec<_> = object.component.children.into_iter().filter(|child| is_new(child)).collect();
                whole.children.extend(new);
            }
        }
    }

    let empty = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//EggMail//EggMail//EN\r\nEND:VCALENDAR\r\n";
    let download = Download {
        content: Bytes::from(whole.map_or_else(|| empty.to_owned(), |whole| whole.to_text())),
        content_type: "text/calendar; charset=utf-8",
        file_name: "calendar.ics".to_owned(),
        original_content_type: None,
    };
    download.into_answer()
}

pub async fn events(call: Call) -> Answer {
    let person = call.person().await?;
    if call.query().value("q").is_some() {
        return found_events(&call, &person).await;
    }

    let (from, to) = view_of(&call)?;
    let calendars = call.api.collections.visible(person.user_id, CollectionKind::Calendar).await?;
    let access: HashMap<Uuid, CollectionAccess> =
        calendars.iter().map(|calendar| (calendar.collection.id, calendar.access)).collect();
    let ids: Vec<Uuid> = access.keys().copied().collect();
    let items = call.api.storage.config.items_between(&ids, from, to).await?;
    let me = Me::of(&call, &person).await?;
    let mut shown: Vec<(OffsetDateTime, InstanceAnswer)> = Vec::new();
    for item in &items {
        let Ok(object) = CalendarObject::parse(&item.content) else {
            continue;
        };
        let access = access.get(&item.collection_id).copied().unwrap_or(CollectionAccess::Read);
        for instance in object.instances(from, to, INSTANCES_OF_ONE) {
            shown.push((instance.starts_at, instance_answer(item, &object, &instance, &me, access)));
        }
    }

    shown.sort_by_key(|(starts_at, _)| *starts_at);
    shown.truncate(MOST_INSTANCES);
    answers::ok(&Listing { items: shown.into_iter().map(|(_, answer)| answer).collect(), next_cursor: None })
}

async fn found_events(call: &Call, person: &Person) -> Answer {
    let mut query = call.query();
    let part = query.text("q", LONGEST_SEARCH).unwrap_or_default();
    query.check()?;
    let calendars = call.api.collections.visible(person.user_id, CollectionKind::Calendar).await?;
    let access: HashMap<Uuid, CollectionAccess> =
        calendars.iter().map(|calendar| (calendar.collection.id, calendar.access)).collect();
    let ids: Vec<Uuid> = access.keys().copied().collect();
    let items = call.api.storage.config.search_items(&ids, part.trim(), MOST_FOUND).await?;
    let me = Me::of(call, person).await?;
    let now = call.api.clock.now();
    let mut shown: Vec<(OffsetDateTime, InstanceAnswer)> = Vec::new();
    for item in &items {
        let access = access.get(&item.collection_id).copied().unwrap_or(CollectionAccess::Read);
        let parsed = CalendarObject::parse(&item.content).ok();
        let Some(object) = parsed.filter(|object| access.is_own() || !is_private(object)) else {
            continue;
        };
        if let Some(instance) = next_or_last(&object, now) {
            shown.push((instance.starts_at, instance_answer(item, &object, &instance, &me, access)));
        }
    }

    shown.sort_by_key(|(starts_at, _)| *starts_at);
    answers::ok(&Listing { items: shown.into_iter().map(|(_, answer)| answer).collect(), next_cursor: None })
}

fn next_or_last(object: &CalendarObject, now: OffsetDateTime) -> Option<Instance> {
    let between = |from: OffsetDateTime, to: OffsetDateTime| object.instances(from, to, INSTANCES_OF_ONE);
    let next = between(now, now.saturating_add(LONGEST_VIEW)).into_iter().next();
    let last = || {
        let ended_at = object.span().1.unwrap_or(now).min(now);
        between(ended_at.saturating_sub(LONGEST_VIEW), ended_at.saturating_add(Duration::SECOND))
            .into_iter()
            .next_back()
    };
    let far = || object.instances(now, now.saturating_add(FARTHEST), 1).into_iter().next();
    next.or_else(last).or_else(far)
}

pub async fn show_event(call: Call) -> Answer {
    let person = call.person().await?;
    let found = find(&call, &person).await?;
    let me = Me::of(&call, &person).await?;
    let occurrence = occurrence_asked(&call, &found.object)?;
    let event = match &occurrence {
        Some(id) => found.object.override_of(id).cloned().unwrap_or_else(|| repetition(found.object.main(), id)),
        None => found.object.main().clone(),
    };
    let mut answer = event_answer(&found.object, &event, &me);
    answer.may_change = found.may_change(&me);
    answer.id = Some(ids::compact(found.item.id));
    answer.calendar_id = Some(ids::compact(found.item.collection_id));
    answers::ok(&answer)
}

pub async fn create_event(call: Call) -> Answer {
    let person = call.person().await?;
    let request: EventRequest = call.read().await?;
    let calendar = match &request.calendar_id {
        Some(Id(id)) => writable_calendar_of(&call, &person, Some(*id)).await?,
        None => call.api.collections.default_of(person.user_id, CollectionKind::Calendar).await?,
    };
    let uid = format!("{}@{}", Uuid::new_v4(), call.api.settings().host_name);
    let blank = Event::new(&uid, EventTime::Utc(call.api.clock.now()), EventTime::Utc(call.api.clock.now()));
    let (event, writer) = checked_event(&call, &person, &request, blank).await?;
    let object = CalendarObject::of_event(&event, call.api.clock.now()).map_err(unwritable)?;
    let saved = done(call.api.collections.save_event(calendar.id, None, &object, ItemCondition::IfNew).await?)?;
    if let Some(mailbox) = writer.filter(|_| request.sends_invitations.unwrap_or(true)) {
        let people = invited(&event);
        let sent = send_about(&call, &person, &mailbox, &object, people, Occasion::New, request.language).await;
        if let Err(error) = sent {
            delete(&call, &saved).await?;
            return Err(error);
        }
    }

    let me = Me::of(&call, &person).await?;
    let answer = EventAnswer {
        id: Some(ids::compact(saved.id)),
        calendar_id: Some(ids::compact(saved.collection_id)),
        ..event_answer(&object, &event, &me)
    };
    answers::created(&format!("{BASE_PATH}/mail/calendar-events/{}", ids::compact(saved.id)), &answer)
}

pub async fn change_event(call: Call) -> Answer {
    let person = call.person().await?;
    let found = find(&call, &person).await?;
    let request: EventRequest = call.read().await?;
    let me = Me::of(&call, &person).await?;
    found.check_change(&me)?;
    let (scope, occurrence) = part_asked(&call, &found.object)?;
    let now = call.api.clock.now();
    let main = found.object.main().clone();
    if main.organizer.as_ref().is_some_and(|organizer| !me.is(&organizer.address)) {
        return change_own_part(&call, found, &request, &me).await;
    }

    let calendar_id = match &request.calendar_id {
        Some(Id(id)) => writable_calendar_of(&call, &person, Some(*id)).await?.id,
        None => found.item.collection_id,
    };
    let planned = match (scope, occurrence) {
        (Scope::One, Some(id)) => {
            let base = found.object.override_of(&id).cloned().unwrap_or_else(|| repetition(&main, &id));
            let (event, _) = checked_event(&call, &person, &request, base.clone()).await?;
            let event = Event { recurrence: None, recurrence_id: Some(id), ..event };
            let object = found.object.replacing(&event, now).map_err(unwritable)?;
            Planned { object, event, shortened: None, day_before: Some(base) }
        }
        (Scope::Following, Some(id)) => {
            let shortened = ended_before(&found.object, &id, now)?;
            let uid = format!("{}@{}", Uuid::new_v4(), call.api.settings().host_name);
            let base = Event { uid, exceptions: Vec::new(), additions: Vec::new(), sequence: 0, ..main.clone() };
            let (event, _) = checked_event(&call, &person, &request, base).await?;
            let recurrence = event.recurrence.map(|rule| rest_of(&main, rule, &found.object.like_start(&id)));
            let event = Event { recurrence, ..event };
            let object = CalendarObject::of_event(&event, now).map_err(unwritable)?;
            Planned { object, event, shortened: Some(shortened), day_before: None }
        }
        _ => {
            let (event, _) = checked_event(&call, &person, &request, main.clone()).await?;
            let keeps_days = event.start == main.start && event.recurrence == main.recurrence;
            let base = if keeps_days { found.object.clone() } else { without_days(&found.object, now)? };
            let event =
                if keeps_days { event } else { Event { exceptions: Vec::new(), additions: Vec::new(), ..event } };
            let object = base.replacing(&event, now).map_err(unwritable)?;
            Planned { object, event, shortened: None, day_before: None }
        }
    };
    let saved = if planned.shortened.is_some() || calendar_id != found.item.collection_id {
        let saved = call.api.collections.save_event(calendar_id, None, &planned.object, ItemCondition::IfNew).await?;
        let saved = done(saved)?;
        let left = match &planned.shortened {
            Some(shortened) => store(&call, &found.item, shortened).await.map(drop),
            None => delete(&call, &found.item).await,
        };
        if let Err(error) = left {
            delete(&call, &saved).await?;
            return Err(error);
        }

        saved
    } else {
        store(&call, &found.item, &planned.object).await?
    };
    if request.sends_invitations.unwrap_or(true)
        && let Some(mailbox) = mailbox_to_write_from(&call, &person, request.mailbox_id.map(|Id(id)| id)).await?
    {
        for (object, people, occasion) in letters_about(&planned, &found.object, now)? {
            send_about(&call, &person, &mailbox, &object, people, occasion, request.language).await?;
        }
    }

    let answer = EventAnswer {
        id: Some(ids::compact(saved.id)),
        calendar_id: Some(ids::compact(saved.collection_id)),
        ..event_answer(&planned.object, &planned.event, &me)
    };
    answers::ok(&answer)
}

fn letters_about(
    planned: &Planned,
    known: &CalendarObject,
    now: OffsetDateTime,
) -> Result<Vec<(CalendarObject, Vec<String>, Occasion)>, ApiError> {
    let before = invited(planned.day_before.as_ref().unwrap_or(known.main()));
    let after = invited(&planned.event);
    if let Some(shortened) = &planned.shortened {
        let shortened = (shortened.clone(), before, Occasion::Changed);
        return Ok(vec![shortened, (planned.object.clone(), after, Occasion::New)]);
    }

    let day = |event: &Event| CalendarObject::of_event(event, now).map_err(unwritable);
    let (was, is) = match &planned.day_before {
        Some(before) => (day(before)?, day(&planned.event)?),
        None => (known.clone(), planned.object.clone()),
    };
    let gone = before.iter().filter(|address| !after.contains(address)).cloned().collect();
    let (invited_before, new) = after.into_iter().partition(|address| before.contains(address));
    let cancel = cancelled(&was, now).map_err(unwritable)?;
    Ok(vec![
        (is.clone(), invited_before, Occasion::Changed),
        (is, new, Occasion::New),
        (cancel, gone, Occasion::Cancelled),
    ])
}

pub async fn remove_event(call: Call) -> Answer {
    let person = call.person().await?;
    let found = find(&call, &person).await?;
    let me = Me::of(&call, &person).await?;
    found.check_change(&me)?;
    let mut query = call.query();
    let tells_people = query.flag("sendsInvitations").unwrap_or(true);
    let language = if query.text("language", 2).as_deref() == Some("vi") { Language::Vi } else { Language::En };
    query.check()?;
    let (scope, occurrence) = part_asked(&call, &found.object)?;
    let now = call.api.clock.now();
    let main = found.object.main().clone();
    let is_organizer = main.organizer.as_ref().is_none_or(|organizer| me.is(&organizer.address));
    let told = match (scope, occurrence) {
        (Scope::One, Some(id)) => {
            let day = found.object.override_of(&id).cloned().unwrap_or_else(|| repetition(&main, &id));
            let mut left = found.object.component.clone();
            left.children.retain(|child| {
                let known = child.first("RECURRENCE-ID").and_then(|line| EventTime::of_line(line).ok());
                known.is_none_or(|known| found.object.instant_of(&known) != found.object.instant_of(&id))
            });
            let left = CalendarObject::of_component(left).map_err(unwritable)?;
            let mut series = left.main().clone();
            series.exceptions.push(id.clone());
            let left = left.replacing(&series, now).map_err(unwritable)?;
            store(&call, &found.item, &left).await?;
            CalendarObject::of_event(&Event { recurrence_id: Some(id), recurrence: None, ..day }, now)
                .map_err(unwritable)?
        }
        (Scope::Following, Some(id)) => {
            let ended = ended_before(&found.object, &id, now)?;
            store(&call, &found.item, &ended).await?;
            if tells_people && is_organizer {
                tell(&call, &person, &ended, invited(&main), Occasion::Changed, language).await?;
            }

            return answers::no_content();
        }
        _ => {
            delete(&call, &found.item).await?;
            found.object
        }
    };
    let has_ended = told.span().1.is_some_and(|ends_at| ends_at < now);
    if tells_people && is_organizer && !has_ended {
        let cancel = cancelled(&told, now).map_err(unwritable)?;
        tell(&call, &person, &cancel, invited(&main), Occasion::Cancelled, language).await?;
    }

    answers::no_content()
}

pub async fn free_busy(call: Call) -> Answer {
    let person = call.person().await?;
    let (from, to) = view_of(&call)?;
    let asked = call.query().text("addresses", 20_000).unwrap_or_default();
    let config = &call.api.storage.config;
    let mut items = Vec::new();
    for address in asked.split(',').map(str::trim).filter(|address| !address.is_empty()).take(MOST_ASKED) {
        let mailbox = config.mailbox_by_address(&address.to_lowercase()).await?;
        let Some(mailbox) = mailbox.filter(|mailbox| mailbox.tenant_id == person.tenant.id) else {
            items.push(FreeBusyAnswer { address: address.to_owned(), is_known: false, busy: Vec::new() });
            continue;
        };
        let mut objects = Vec::new();
        for user_id in owners_of(&call.api.storage, mailbox.id).await? {
            let calendars = config.collections(user_id, CollectionKind::Calendar).await?;
            let ids: Vec<Uuid> = calendars.iter().map(|calendar| calendar.id).collect();
            let found = config.items_between(&ids, from, to).await?;
            objects.extend(found.iter().filter_map(|item| CalendarObject::parse(&item.content).ok()));
        }

        let busy = busy_periods(&objects, from, to).into_iter().map(|period| BusyAnswer {
            starts_at: timestamps::iso_milliseconds(period.starts_at),
            ends_at: timestamps::iso_milliseconds(period.ends_at),
        });
        items.push(FreeBusyAnswer { address: address.to_owned(), is_known: true, busy: busy.collect() });
    }

    answers::ok(&Listing { items, next_cursor: None })
}

async fn change_own_part(call: &Call, found: Found, request: &EventRequest, me: &Me) -> Answer {
    let now = call.api.clock.now();
    check_reminders(&request.reminders)?;
    let changed =
        Event { reminders: request.reminders.clone(), is_free: request.is_free, ..found.object.main().clone() };
    let object = found.object.replacing(&changed, now).map_err(unwritable)?;
    let object = object.stamped_like(&found.object).map_err(unwritable)?;
    let saved = store(call, &found.item, &object).await?;
    let answer = EventAnswer {
        id: Some(ids::compact(saved.id)),
        calendar_id: Some(ids::compact(saved.collection_id)),
        ..event_answer(&object, &changed, me)
    };
    answers::ok(&answer)
}

async fn tell(
    call: &Call,
    person: &Person,
    object: &CalendarObject,
    people: Vec<String>,
    occasion: Occasion,
    language: Language,
) -> Result<(), ApiError> {
    match mailbox_to_write_from(call, person, None).await? {
        Some(mailbox) => send_about(call, person, &mailbox, object, people, occasion, language).await,
        None => Ok(()),
    }
}

async fn store(call: &Call, item: &CollectionItem, object: &CalendarObject) -> Result<CollectionItem, ApiError> {
    let condition = ItemCondition::IfUnchanged(item.change_sequence);
    done(call.api.collections.save_event(item.collection_id, Some(&item.name), object, condition).await?)
}

async fn delete(call: &Call, item: &CollectionItem) -> Result<(), ApiError> {
    let now = call.api.clock.now();
    call.api.storage.config.delete_item(item.collection_id, &item.name, ItemCondition::Always, now).await?;
    Ok(())
}

async fn find(call: &Call, person: &Person) -> Result<Found, ApiError> {
    let unknown = || ApiError::not_found("Event not found.");
    let id = call.path_id("eventId").ok_or_else(unknown)?;
    let config = &call.api.storage.config;
    let item = config.collection_item_by_id(person.user_id, id).await?.ok_or_else(unknown)?;
    let calendar = config.visible_collection(person.user_id, item.collection_id).await?.ok_or_else(unknown)?;
    let object = CalendarObject::parse(&item.content).map_err(|_| unknown())?;
    if !calendar.access.is_own() && is_private(&object) {
        return Err(unknown());
    }

    Ok(Found { item, object, access: calendar.access })
}

async fn calendar_of(call: &Call, person: &Person, id: Option<Uuid>) -> Result<VisibleCollection, ApiError> {
    let unknown = || ApiError::not_found("Calendar not found.");
    let calendar = call.api.storage.config.visible_collection(person.user_id, id.ok_or_else(unknown)?).await?;
    calendar.filter(|calendar| calendar.collection.kind == CollectionKind::Calendar).ok_or_else(unknown)
}

async fn writable_calendar_of(call: &Call, person: &Person, id: Option<Uuid>) -> Result<Collection, ApiError> {
    let calendar = calendar_of(call, person, id).await?;
    if calendar.access.may_write() { Ok(calendar.collection) } else { Err(read_only()) }
}

async fn own_calendar_of(call: &Call, person: &Person) -> Result<VisibleCollection, ApiError> {
    let calendar = calendar_of(call, person, call.path_id("calendarId")).await?;
    if calendar.access.is_own() {
        return Ok(calendar);
    }

    Err(ApiError::forbidden("The calendar belongs to somebody else.").reason("not_the_owner"))
}

fn view_of(call: &Call) -> Result<(OffsetDateTime, OffsetDateTime), ApiError> {
    let mut query = call.query();
    let (from, to) = (query.time("from"), query.time("to"));
    query.check()?;
    match (from, to) {
        (Some(from), Some(to)) if from < to && to - from <= LONGEST_VIEW => Ok((from, to)),
        _ => Err(ApiError::invalid("from", "Name a time from and to, at most 400 days apart.")),
    }
}

fn occurrence_asked(call: &Call, object: &CalendarObject) -> Result<Option<EventTime>, ApiError> {
    let mut query = call.query();
    let key = query.text("occurrence", 40);
    query.check()?;
    let unknown = || ApiError::invalid("occurrence", "The event does not take place on this day.");
    key.map(|key| object.occurrence(&key).ok_or_else(unknown)).transpose()
}

fn part_asked(call: &Call, object: &CalendarObject) -> Result<(Scope, Option<EventTime>), ApiError> {
    let occurrence = occurrence_asked(call, object)?;
    let scope = scope_asked(call, occurrence.is_some())?;
    let is_whole = |id: &EventTime| scope == Scope::Following && !has_days_before(object, id);
    if occurrence.as_ref().is_some_and(is_whole) { Ok((Scope::All, None)) } else { Ok((scope, occurrence)) }
}

fn has_days_before(object: &CalendarObject, id: &EventTime) -> bool {
    let (from, at) = (object.instant_of(&object.main().start), object.instant_of(id));
    let mut changed_days = object.events.iter().filter_map(|event| event.recurrence_id.as_ref());
    changed_days.any(|day| object.instant_of(day) < at) || !object.instances(from, at, 1).is_empty()
}

fn scope_asked(call: &Call, has_occurrence: bool) -> Result<Scope, ApiError> {
    match (call.query().value("scope"), has_occurrence) {
        (None | Some("one"), true) => Ok(Scope::One),
        (Some("following"), true) => Ok(Scope::Following),
        (None | Some("all"), false) | (Some("all"), true) => Ok(Scope::All),
        _ => Err(ApiError::invalid("scope", "Must be all, or one or following together with an occurrence.")),
    }
}

fn checked_calendar(request: CalendarRequest) -> Result<(Option<String>, Option<String>), ApiError> {
    let mut errors = FieldErrors::default();
    let name = request.name.map(|name| name.trim().to_owned());
    if name.as_deref().is_some_and(|name| !is_name(name, LONGEST_NAME)) {
        errors.add("name", format!("Use 1 to {LONGEST_NAME} characters without control characters."));
    }

    if request.color.as_deref().is_some_and(|color| !COLORS.contains(&color)) {
        errors.add("color", format!("Must be one of: {}.", COLORS.join(", ")));
    }

    errors.check()?;
    Ok((name, request.color))
}

async fn checked_event(
    call: &Call,
    person: &Person,
    request: &EventRequest,
    base: Event,
) -> Result<(Event, Option<eggmail_storage::records::Mailbox>), ApiError> {
    let mut errors = FieldErrors::default();
    let zone = request.time_zone.as_deref().map(str::trim).filter(|zone| !zone.is_empty());
    if zone.is_some_and(|zone| Zone::named(zone).is_none()) {
        errors.add("timeZone", "Must be the name of a time zone, such as Asia/Ho_Chi_Minh.");
    }

    let start = time_of(&request.start, zone, "start", &mut errors);
    let end = time_of(&request.end, zone, "end", &mut errors);
    if let (Some(start), Some(end)) = (&start, &end) {
        let is_too_short = if start.is_date() { end.local() <= start.local() } else { end.local() < start.local() };
        if start.is_date() != end.is_date() || is_too_short {
            errors.add("end", "Must be after the start, and a day when the start is a day.");
        }
    }

    let text = |value: &Option<String>| value.clone().filter(|value| !value.trim().is_empty());
    let (location, url, description) = (text(&request.location), text(&request.url), text(&request.description));
    for (value, field) in [(Some(&request.summary), "summary"), (location.as_ref(), "location"), (url.as_ref(), "url")]
    {
        if value.is_some_and(|value| is_longer_than(value, LONGEST_LINE) || value.contains(['\r', '\n', '\0'])) {
            errors.add(field, format!("At most {LONGEST_LINE} characters on one line."));
        }
    }

    if description.as_deref().is_some_and(|text| is_longer_than(text, LONGEST_DESCRIPTION)) {
        errors.add("description", format!("At most {LONGEST_DESCRIPTION} characters."));
    }

    let recurrence = match request.recurrence.as_deref().filter(|rule| !rule.trim().is_empty()) {
        None => None,
        Some(rule) => match Recurrence::parse(rule.trim().trim_start_matches("RRULE:")) {
            Ok(rule) => Some(rule),
            Err(_) => {
                errors.add("recurrence", "Must be a rule like FREQ=WEEKLY;BYDAY=MO,WE (RFC 5545).");
                None
            }
        },
    };
    let attendees = checked_attendees(request, &base, &mut errors);
    errors.check()?;
    check_reminders(&request.reminders)?;
    let writer = mailbox_to_write_from(call, person, request.mailbox_id.as_ref().map(|Id(id)| *id)).await?;
    if writer.is_none() && !attendees.is_empty() {
        return Err(ApiError::invalid("attendees", "You need a mailbox to invite people."));
    }

    let organizer = base.organizer.clone().or_else(|| {
        writer.as_ref().map(|mailbox| {
            let name = Some(mailbox.display_name.as_str()).filter(|name| !name.trim().is_empty());
            Party { answer: Reply::Accepted, ..Party::new(&mailbox.address, name) }
        })
    });
    let summary = Some(request.summary.trim().to_owned()).filter(|summary| !summary.is_empty());
    let event = Event {
        sequence: base.sequence + 1,
        start: start.unwrap_or_else(|| base.start.clone()),
        end: end.unwrap_or_else(|| base.end.clone()),
        summary,
        description,
        location,
        url,
        is_free: request.is_free,
        is_private: request.is_private,
        recurrence,
        has_unknown_recurrence: false,
        organizer: organizer.filter(|_| !attendees.is_empty()),
        attendees,
        reminders: request.reminders.clone(),
        status: EventStatus::Confirmed,
        ..base
    };
    Ok((event, writer))
}

fn checked_attendees(request: &EventRequest, base: &Event, errors: &mut FieldErrors) -> Vec<Party> {
    if request.attendees.len() > MOST_ATTENDEES {
        errors.add("attendees", format!("At most {MOST_ATTENDEES} people."));
    }

    let mut attendees: Vec<Party> = Vec::new();
    for (index, attendee) in request.attendees.iter().take(MOST_ATTENDEES).enumerate() {
        let address = attendee.address.trim();
        let is_usable = EmailAddress::parse(address, true).is_ok_and(|address| !address.is_null());
        if !is_usable || attendee.name.as_deref().is_some_and(|name| !name.is_empty() && !is_name(name, LONGEST_LINE)) {
            errors.add(format!("attendees[{index}]"), "Not a valid email address.");
            continue;
        }

        if attendees.iter().any(|known| known.is(address)) {
            continue;
        }

        let known = base.attendees.iter().find(|known| known.is(address));
        let new = Party::new(address, attendee.name.as_deref().filter(|name| !name.trim().is_empty()));
        attendees.push(Party { is_optional: attendee.is_optional, ..known.cloned().unwrap_or(new) });
    }

    attendees
}

fn check_reminders(reminders: &[i64]) -> Result<(), ApiError> {
    let is_usable = |minutes: &i64| (0..=LONGEST_REMINDER).contains(minutes);
    if reminders.len() > MOST_REMINDERS || !reminders.iter().all(is_usable) {
        let problem = format!("At most {MOST_REMINDERS} reminders, each some minutes before the start.");
        return Err(ApiError::invalid("reminders", problem));
    }

    Ok(())
}

fn time_of(text: &str, zone: Option<&str>, field: &'static str, errors: &mut FieldErrors) -> Option<EventTime> {
    let digits: String = text.trim().chars().filter(|character| !matches!(character, '-' | ':')).collect();
    let digits = digits.split('.').next().unwrap_or_default().to_owned();
    let has_offset = text.trim().ends_with(['Z', 'z']);
    let digits = if has_offset && !digits.ends_with(['Z', 'z']) { format!("{digits}Z") } else { digits };
    let time = EventTime::parse(&digits, zone);
    if time.is_none() {
        errors.add(field, "Write a day like 2027-03-01, or a time like 2027-03-01T09:00.");
    }

    match time {
        Some(EventTime::Local { zone: None, .. }) => {
            errors.add("timeZone", "Name the time zone of the times.");
            None
        }
        time => time,
    }
}

fn invited(event: &Event) -> Vec<String> {
    let organizer = event.organizer.as_ref();
    let others = event.attendees.iter().filter(|attendee| organizer.is_none_or(|own| !own.is(&attendee.address)));
    others.map(|attendee| attendee.address.clone()).collect()
}

fn repetition(main: &Event, id: &EventTime) -> Event {
    let length = main.end.local() - main.start.local();
    Event {
        start: id.clone(),
        end: main.end.moved_to(id.local().saturating_add(length)),
        recurrence_id: Some(id.clone()),
        recurrence: None,
        exceptions: Vec::new(),
        additions: Vec::new(),
        ..main.clone()
    }
}

fn rest_of(main: &Event, rule: Recurrence, from: &EventTime) -> Recurrence {
    let is_kept = main.recurrence.as_ref() == Some(&rule);
    let Some(count) = rule.count.filter(|_| is_kept) else {
        return rule;
    };
    let from = from.local();
    let earlier = rule.occurrences(main.start.local(), Some(from)).take_while(|day| *day < from).count();
    let left = count.saturating_sub(u32::try_from(earlier).unwrap_or(u32::MAX)).max(1);
    Recurrence { count: Some(left), ..rule }
}

fn ended_before(object: &CalendarObject, id: &EventTime, now: OffsetDateTime) -> Result<CalendarObject, ApiError> {
    let mut main = object.main().clone();
    let last = match id {
        EventTime::Date(date) => EventTime::Date(date.previous_day().unwrap_or(*date)),
        id => EventTime::Utc(object.instant_of(id).saturating_sub(Duration::SECOND)),
    };
    let rule = main.recurrence.take().unwrap_or_else(|| Recurrence::every(Frequency::Daily));
    main.recurrence = Some(Recurrence { count: None, until: Some(last), ..rule });
    main.sequence += 1;
    let from = object.instant_of(id);
    let mut component = object.component.clone();
    component.children.retain(|child| {
        let known = child.first("RECURRENCE-ID").and_then(|line| EventTime::of_line(line).ok());
        known.is_none_or(|known| object.instant_of(&known) < from)
    });
    let object = CalendarObject::of_component(component).map_err(unwritable)?;
    object.replacing(&main, now).map_err(unwritable)
}

fn without_days(object: &CalendarObject, now: OffsetDateTime) -> Result<CalendarObject, ApiError> {
    match object.without_overrides() {
        Ok(object) => Ok(object),
        Err(_) => CalendarObject::of_event(object.main(), now).map_err(unwritable),
    }
}

fn unwritable(error: eggmail_calendar::CalendarError) -> ApiError {
    ApiError::invalid("$", format!("The event cannot be written: {error}."))
}

pub struct Me(Vec<OwnAddresses>);

impl Me {
    pub async fn of(call: &Call, person: &Person) -> Result<Self, ApiError> {
        let config = &call.api.storage.config;
        let mut addresses = Vec::new();
        for membership in config.mailboxes_of_user(person.user_id).await? {
            addresses.push(OwnAddresses::of(config, membership.mailbox.id).await?);
        }

        Ok(Self(addresses))
    }

    pub fn is(&self, address: &str) -> bool {
        self.0.iter().any(|own| own.contains(address))
    }

    pub fn attendee<'e>(&self, event: &'e Event) -> Option<&'e Party> {
        event.attendees.iter().find(|attendee| self.is(&attendee.address))
    }

    fn is_organizer(&self, event: &Event) -> bool {
        event.organizer.as_ref().is_none_or(|organizer| self.is(&organizer.address))
    }
}

pub fn answer_name(answer: Reply) -> &'static str {
    match answer {
        Reply::Waiting => "waiting",
        Reply::Accepted => "accepted",
        Reply::Tentative => "tentative",
        Reply::Declined => "declined",
    }
}

fn shown_time(time: &EventTime) -> String {
    let local = time.local();
    if time.is_date() {
        return local.date().to_string();
    }

    let suffix = if matches!(time, EventTime::Utc(_)) { "Z" } else { "" };
    format!("{}T{:02}:{:02}:{:02}{suffix}", local.date(), local.hour(), local.minute(), local.second())
}

pub fn event_answer(object: &CalendarObject, event: &Event, me: &Me) -> EventAnswer {
    let party = |party: &Party| PartyAnswer {
        name: party.name.clone(),
        address: party.address.clone(),
        answer: answer_name(party.answer),
        is_optional: party.is_optional,
        is_me: me.is(&party.address),
    };
    EventAnswer {
        id: None,
        calendar_id: None,
        occurrence: event.recurrence_id.as_ref().map(|id| object.like_start(id).written()),
        uid: event.uid.clone(),
        summary: event.summary.clone(),
        description: event.description.clone(),
        location: event.location.clone(),
        url: event.url.clone(),
        start: shown_time(&event.start),
        end: shown_time(&event.end),
        time_zone: event.start.zone().map(str::to_owned),
        is_all_day: event.start.is_date(),
        starts_at: timestamps::iso_milliseconds(object.instant_of(&event.start)),
        ends_at: timestamps::iso_milliseconds(object.instant_of(&event.end)),
        is_free: event.is_free,
        is_private: event.is_private,
        is_cancelled: event.status == EventStatus::Cancelled,
        recurrence: event.recurrence.as_ref().map(Recurrence::to_text),
        is_repeating: object.main().is_repeating(),
        reminders: event.reminders.clone(),
        organizer: event.organizer.as_ref().map(party),
        attendees: event.attendees.iter().map(party).collect(),
        is_organizer: me.is_organizer(event),
        my_answer: me.attendee(event).map(|attendee| answer_name(attendee.answer)),
        may_change: true,
    }
}

fn instance_answer(
    item: &CollectionItem,
    object: &CalendarObject,
    instance: &Instance,
    me: &Me,
    access: CollectionAccess,
) -> InstanceAnswer {
    let is_hidden = !access.is_own() && is_private(object);
    let event = &object.events[instance.event];
    let is_all_day = event.start.is_date();
    let shown = |at: OffsetDateTime| {
        if is_all_day { at.date().to_string() } else { timestamps::iso_milliseconds(at) }
    };
    InstanceAnswer {
        event_id: ids::compact(item.id),
        calendar_id: ids::compact(item.collection_id),
        occurrence: instance.recurrence_id.as_ref().map(|id| object.like_start(id).written()),
        summary: event.summary.clone().filter(|_| !is_hidden),
        location: event.location.clone().filter(|_| !is_hidden),
        starts_at: timestamps::iso_milliseconds(instance.starts_at),
        ends_at: timestamps::iso_milliseconds(instance.ends_at),
        start: shown(instance.starts_at),
        end: shown(instance.ends_at),
        is_all_day,
        is_free: event.is_free,
        is_cancelled: event.status == EventStatus::Cancelled,
        is_repeating: object.main().is_repeating(),
        reminders: if access.is_own() { event.reminders.clone() } else { Vec::new() },
        has_attendees: !event.attendees.is_empty() && !is_hidden,
        is_organizer: me.is_organizer(event),
        my_answer: me.attendee(event).map(|attendee| answer_name(attendee.answer)),
        is_own: access.is_own(),
        is_private: event.is_private,
        may_open: !is_hidden,
    }
}

pub fn conflicts_with(objects: &[CalendarObject], from: OffsetDateTime, to: OffsetDateTime, uid: &str) -> Vec<String> {
    let mut titles: BTreeSet<String> = BTreeSet::new();
    for object in objects.iter().filter(|object| object.main().uid != uid) {
        for instance in object.instances(from, to, INSTANCES_OF_ONE) {
            let event = &object.events[instance.event];
            if !event.is_free && event.status != EventStatus::Cancelled && instance.ends_at > instance.starts_at {
                titles.insert(event.summary.clone().unwrap_or_default());
            }
        }
    }

    titles.into_iter().collect()
}

fn calendar_answer(calendar: VisibleCollection, first: Option<Uuid>) -> CalendarAnswer {
    let VisibleCollection { collection: calendar, access } = calendar;
    CalendarAnswer {
        access: access.name(),
        owner: None,
        shared_with: 0,
        id: ids::compact(calendar.id),
        is_default: first == Some(calendar.id),
        name: calendar.name,
        color: calendar.color.filter(|color| COLORS.contains(&color.as_str())).unwrap_or_else(|| COLORS[0].to_owned()),
    }
}
