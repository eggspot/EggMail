use eggmail_calendar::invitation::{Method, cancelled, is_newer, merged, with_reply, without_cancelled};
use eggmail_calendar::{CalendarError, CalendarObject};
use eggmail_core::clock::Clock;
use eggmail_mime::MimeMessage;
use eggmail_storage::Storage;
use eggmail_storage::records::{CollectionItem, ItemCondition, Mailbox, MailboxPermission};
use memchr::memmem;
use uuid::Uuid;

use crate::error::Result;
use crate::personal_collections::PersonalCollections;

const LONGEST_INVITATION: usize = 1024 * 1024;

pub fn invitation_in(raw: &[u8]) -> Option<CalendarObject> {
    if memmem::find(raw, b"text/calendar").is_none() && memmem::find(raw, b"BEGIN:VCALENDAR").is_none() {
        return None;
    }

    let message = MimeMessage::parse(raw);
    let part = message.parts().find(|part| part.content_type().matches("text", "calendar"))?;
    CalendarObject::parse(&part.text(LONGEST_INVITATION).text).ok()
}

pub async fn follow_invitation(
    storage: &Storage,
    collections: &PersonalCollections,
    clock: &dyn Clock,
    mailbox: &Mailbox,
    raw: &[u8],
    sender: &str,
) -> Result<bool> {
    let Some(arrived) = invitation_in(raw) else {
        return Ok(false);
    };
    let mut is_changed = false;
    for user_id in owners_of(storage, mailbox.id).await? {
        for item in storage.config.items_with_uid(user_id, &arrived.main().uid).await? {
            let Ok(known) = CalendarObject::parse(&item.content) else {
                continue;
            };
            if let Ok(Some(changed)) = after(&known, &arrived, sender, clock) {
                is_changed |= save(collections, &item, &changed).await?;
            }
        }
    }

    Ok(is_changed)
}

fn after(
    known: &CalendarObject,
    arrived: &CalendarObject,
    sender: &str,
    clock: &dyn Clock,
) -> std::result::Result<Option<CalendarObject>, CalendarError> {
    let now = clock.now();
    let is_from_organizer = known.main().organizer.as_ref().is_some_and(|organizer| organizer.is(sender));
    match Method::of(arrived) {
        Method::Reply => {
            let is_about_sender = arrived.main().attendees.iter().all(|attendee| attendee.is(sender));
            if is_about_sender { with_reply(known, arrived, now) } else { Ok(None) }
        }
        Method::Request if is_from_organizer && is_newer(arrived, known) => {
            keeping_answers(known, merged(known, arrived, now)?, now).map(Some)
        }
        Method::Cancel if is_from_organizer => {
            without_cancelled(known, arrived, now)?.map_or_else(|| cancelled(known, now), Ok).map(Some)
        }
        Method::Request | Method::Cancel | Method::Publish => Ok(None),
    }
}

fn keeping_answers(
    known: &CalendarObject,
    update: CalendarObject,
    now: time::OffsetDateTime,
) -> std::result::Result<CalendarObject, CalendarError> {
    let is_same_time = known.main().start == update.main().start && known.main().end == update.main().end;
    if !is_same_time {
        return Ok(update);
    }

    let mut event = update.main().clone();
    for attendee in &mut event.attendees {
        if let Some(before) = known.main().attendees.iter().find(|before| before.is(&attendee.address)) {
            attendee.answer = before.answer;
        }
    }

    event.reminders.clone_from(&known.main().reminders);
    update.replacing(&event, now)?.stamped_like(&update)
}

async fn save(collections: &PersonalCollections, item: &CollectionItem, changed: &CalendarObject) -> Result<bool> {
    let condition = ItemCondition::IfUnchanged(item.change_sequence);
    Ok(collections.save_event(item.collection_id, Some(&item.name), changed, condition).await?.is_ok())
}

pub async fn owners_of(storage: &Storage, mailbox_id: Uuid) -> Result<Vec<Uuid>> {
    let members = storage.config.mailbox_members(mailbox_id).await?;
    let owners = members.into_iter().filter(|member| member.permission == MailboxPermission::Manage);
    Ok(owners.map(|member| member.user_id).collect())
}
