use eggmail_calendar::invitation::{
    Method, is_newer, merged, reply, with_answer, with_reply, without_cancelled, without_method,
};
use eggmail_calendar::{Answer as Reply, CalendarObject, Party};
use eggmail_core::ids;
use eggmail_storage::records::{
    CollectionItem, CollectionKind, ItemCondition, MailMessage, MailUpdate, MailboxPermission,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::access::OpenMailbox;
use super::calendars::{EventAnswer, Me, answer_name, conflicts_with, event_answer};
use super::contacts::done;
use super::invitation_mail::{Language, Occasion, send_about};
use super::messages::{raw_of, unknown_message};
use super::organizing::apply;
use crate::api::answers::{self, Answer};
use crate::api::background::run_where_it_fits;
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::json::Id;
use crate::mailboxes::invitations::invitation_in;

const KEYWORD_START: &str = "$invitation-";
const ANSWERS: [Reply; 3] = [Reply::Accepted, Reply::Tentative, Reply::Declined];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InvitationAnswer {
    method: String,
    event: EventAnswer,
    event_id: Option<String>,
    my_answer: Option<&'static str>,
    can_answer: bool,
    is_outdated: bool,
    conflicts: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AnswerRequest {
    answer: ReplyName,
    calendar_id: Option<Id>,
    #[serde(default)]
    language: Language,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReplyName {
    Accepted,
    Tentative,
    Declined,
}

impl From<ReplyName> for Reply {
    fn from(name: ReplyName) -> Self {
        match name {
            ReplyName::Accepted => Self::Accepted,
            ReplyName::Tentative => Self::Tentative,
            ReplyName::Declined => Self::Declined,
        }
    }
}

struct Opened {
    open: OpenMailbox,
    message: MailMessage,
    object: CalendarObject,
    known: Option<(CollectionItem, CalendarObject)>,
}

pub async fn show(call: Call) -> Answer {
    let opened = open_invitation(&call, MailboxPermission::Read).await?;
    let me = Me::of(&call, &opened.open.person).await?;
    let main = opened.object.main();
    let (from, to) = (opened.object.instant_of(&main.start), opened.object.instant_of(&main.end));
    let config = &call.api.storage.config;
    let calendars = call.api.collections.all(opened.open.person.user_id, CollectionKind::Calendar).await?;
    let calendar_ids: Vec<Uuid> = calendars.iter().map(|calendar| calendar.id).collect();
    let items = config.items_between(&calendar_ids, from, to).await?;
    let objects: Vec<CalendarObject> =
        items.iter().filter_map(|item| CalendarObject::parse(&item.content).ok()).collect();
    let method = Method::of(&opened.object);
    let is_from_me = main.organizer.as_ref().is_some_and(|organizer| me.is(&organizer.address));
    let known = opened.known.as_ref();
    let is_outdated = known.is_some_and(|(_, known)| !is_newer(&opened.object, known));
    let kept = known.and_then(|(_, known)| {
        let day = main.recurrence_id.as_ref();
        let event = day.map_or_else(|| Some(known.main()), |day| known.override_of(day))?;
        me.attendee(event).map(|attendee| attendee.answer)
    });
    let kept = kept.filter(|answer| *answer != Reply::Waiting).or_else(|| answered_before(&opened.message));
    answers::ok(&InvitationAnswer {
        method: method.name().to_lowercase(),
        event: event_answer(&opened.object, main, &me),
        event_id: known.map(|(item, _)| ids::compact(item.id)),
        my_answer: kept.map(answer_name),
        can_answer: matches!(method, Method::Request | Method::Publish) && !is_from_me && !is_outdated,
        is_outdated,
        conflicts: conflicts_with(&objects, from, to, &main.uid),
    })
}

pub async fn answer(call: Call) -> Answer {
    let Opened { open, message, object, known } = open_invitation(&call, MailboxPermission::Send).await?;
    let request: AnswerRequest = call.read().await?;
    let given = Reply::from(request.answer);
    let method = Method::of(&object);
    if !matches!(method, Method::Request | Method::Publish) {
        let detail = "This message asks for no answer.";
        return Err(ApiError::conflict(detail).reason("not_an_invitation"));
    }

    let (person, now) = (&open.person, call.api.clock.now());
    let me = Me::of(&call, person).await?;
    let unreadable = |error: eggmail_calendar::CalendarError| {
        ApiError::invalid("$", format!("The invitation cannot be used: {error}."))
    };
    let attendee = me.attendee(object.main()).cloned();
    let attendee = attendee.unwrap_or_else(|| Party::new(&open.mailbox.address, Some(&open.mailbox.display_name)));
    let current = match &known {
        Some((_, known)) if !is_newer(&object, known) => known.clone(),
        Some((_, known)) => merged(known, &object, now).map_err(unreadable)?,
        None => without_method(&object).map_err(unreadable)?,
    };
    let reply = reply(&object, &attendee, given, now).map_err(unreadable)?;
    let is_one_day = object.main().recurrence_id.is_some();
    let answered = if is_one_day {
        with_reply(&current, &reply, now)
    } else {
        with_answer(&current, &attendee.address, given, now)
    };
    let answered = answered.map_err(unreadable)?.unwrap_or(current);
    match (given, &known) {
        (Reply::Declined, Some((item, known))) => {
            let other_days = if is_one_day { without_cancelled(known, &object, now) } else { Ok(None) };
            if let Some(other_days) = other_days.map_err(unreadable)? {
                let condition = ItemCondition::IfUnchanged(item.change_sequence);
                let collections = &call.api.collections;
                done(collections.save_event(item.collection_id, Some(&item.name), &other_days, condition).await?)?;
            } else {
                let config = &call.api.storage.config;
                config.delete_item(item.collection_id, &item.name, ItemCondition::Always, now).await?;
            }
        }
        (Reply::Declined, None) => {}
        (_, Some((item, _))) => {
            let condition = ItemCondition::IfUnchanged(item.change_sequence);
            let collections = &call.api.collections;
            done(collections.save_event(item.collection_id, Some(&item.name), &answered, condition).await?)?;
        }
        (_, None) => {
            let calendars = call.api.collections.all(person.user_id, CollectionKind::Calendar).await?;
            let wanted = request.calendar_id.map(|Id(id)| id);
            let calendar = calendars.iter().find(|calendar| wanted.is_none_or(|wanted| calendar.id == wanted));
            let calendar = calendar.ok_or_else(|| ApiError::invalid("calendarId", "There is no such calendar."))?;
            done(call.api.collections.save_event(calendar.id, None, &answered, ItemCondition::Always).await?)?;
        }
    }

    let organizer = object.main().organizer.as_ref().filter(|organizer| !me.is(&organizer.address));
    if let Some(organizer) = organizer.filter(|_| method == Method::Request) {
        let (people, occasion) = (vec![organizer.address.clone()], Occasion::Answered(given));
        send_about(&call, person, &open.mailbox, &reply, people, occasion, request.language).await?;
    }

    let update = MailUpdate {
        add_keywords: vec![keyword_of(given)],
        remove_keywords: ANSWERS.into_iter().filter(|answer| *answer != given).map(keyword_of).collect(),
        ..MailUpdate::default()
    };
    apply(&call.api, open.mailbox.id, &[message.id], update).await?;
    answers::no_content()
}

async fn open_invitation(call: &Call, needed: MailboxPermission) -> Result<Opened, ApiError> {
    let open = call.mailbox(needed).await?;
    let id = call.path_id("messageId").ok_or_else(unknown_message)?;
    let message = call.api.storage.mail.message(open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let raw = raw_of(&call.api, open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let object = run_where_it_fits(raw.len(), move || Ok(invitation_in(&raw))).await?;
    let object = object.ok_or_else(|| ApiError::not_found("The message carries no invitation."))?;
    let items = call.api.storage.config.items_with_uid(open.person.user_id, &object.main().uid).await?;
    let mut read = items.into_iter().filter_map(|item| {
        let object = CalendarObject::parse(&item.content).ok()?;
        Some((item, object))
    });
    let known = read.next();
    Ok(Opened { open, message, object, known })
}

fn keyword_of(answer: Reply) -> String {
    format!("{KEYWORD_START}{}", answer_name(answer))
}

fn answered_before(message: &MailMessage) -> Option<Reply> {
    let has = |answer: &Reply| message.keywords.split_whitespace().any(|keyword| keyword == keyword_of(*answer));
    ANSWERS.into_iter().find(has)
}
