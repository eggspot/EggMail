use std::collections::HashMap;

use bytes::Bytes;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    IdempotencyKey, MailFlags, MailFolderRole, MailMessage, MailTimer, MailTimerKind, MailUpdate, Mailbox,
    MailboxPermission, Tenant,
};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use super::access::{OpenMailbox, folders_of};
use super::compose::{ComposeRequest, Purpose, compose};
use super::drafts::{draft_of, unknown_draft};
use super::messages::raw_of;
use super::organizing::{ChosenThreads, apply, selected};
use super::sending::refused;
use crate::api::Api;
use crate::api::answers::{self, Answer, Listing};
use crate::api::background::run_where_it_fits;
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::json::Id;
use crate::api::query::parse_time;
use crate::api::sending::MAILBOX_KEY_PREFIX;
use crate::mailboxes::sending::{MailSendError, MailSent, OutgoingMail};

const LONGEST_WAIT: Duration = Duration::days(366);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnoozeRequest {
    message_ids: Option<Vec<Id>>,
    threads: Option<ChosenThreads>,
    until: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScheduleRequest {
    send_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TimerAnswer {
    message_id: String,
    kind: &'static str,
    due_at: String,
}

pub async fn timers(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let timers = call.api.storage.mail.timers(open.mailbox.id).await?;
    answers::ok(&Listing { items: timers.iter().map(timer_answer).collect(), next_cursor: None })
}

pub async fn snooze(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let request: SnoozeRequest = call.read().await?;
    let now = call.api.clock.now();
    let until = later_time(&request.until, "until", now)?;
    let ids = selected(&call.api, open.mailbox.id, request.message_ids, request.threads).await?;
    let timers = put_off(&call.api, &open, &ids, until).await?;
    answers::ok(&Listing { items: timers.iter().map(timer_answer).collect(), next_cursor: None })
}

pub async fn put_off(
    api: &Api,
    open: &OpenMailbox,
    ids: &[Uuid],
    until: OffsetDateTime,
) -> Result<Vec<MailTimer>, ApiError> {
    let (store, now) = (&api.storage.mail, api.clock.now());
    folders_of(api, &open.mailbox).await?;
    let snoozed = store.ensure_role_folder(open.mailbox.id, MailFolderRole::Snoozed, now).await?;
    let earlier: HashMap<Uuid, MailTimer> =
        store.timers(open.mailbox.id).await?.into_iter().map(|timer| (timer.message_id, timer)).collect();
    let messages = store.messages(open.mailbox.id, ids).await?;
    let timer_of = |message: &MailMessage| MailTimer {
        mailbox_id: open.mailbox.id,
        message_id: message.id,
        kind: MailTimerKind::Snooze,
        due_at: until,
        user_id: open.person.user_id,
        return_folder_id: if message.folder_id == snoozed.id {
            earlier.get(&message.id).and_then(|timer| timer.return_folder_id)
        } else {
            Some(message.folder_id)
        },
    };
    let waits = |message: &&MailMessage| !message.flags.contains(MailFlags::DRAFT);
    let timers: Vec<MailTimer> = messages.iter().filter(waits).map(timer_of).collect();
    let ids: Vec<Uuid> = timers.iter().map(|timer| timer.message_id).collect();
    store.set_timers(&timers).await?;
    let update = MailUpdate { move_to_folder_id: Some(snoozed.id), ..MailUpdate::default() };
    apply(api, open.mailbox.id, &ids, update).await?;
    Ok(timers)
}

pub async fn schedule(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let id = call.path_id("messageId").ok_or_else(unknown_draft)?;
    let draft = draft_of(&call.api, open.mailbox.id, id).await?;
    let request: ScheduleRequest = call.read().await?;
    let now = call.api.clock.now();
    let due_at = later_time(&request.send_at, "sendAt", now)?;
    let _reservation = call.api.send_budget.reserve(call.api.settings().smtp.max_message_size)?;
    let raw = raw_of(&call.api, open.mailbox.id, id).await?.ok_or_else(unknown_draft)?;
    compose(&call.api, &open.mailbox, request_of(id, raw).await?, Purpose::Sending).await?;
    let store = &call.api.storage.mail;
    let scheduled = store.ensure_role_folder(open.mailbox.id, MailFolderRole::Scheduled, now).await?;
    let timer = MailTimer {
        mailbox_id: open.mailbox.id,
        message_id: id,
        kind: MailTimerKind::Send,
        due_at,
        user_id: open.person.user_id,
        return_folder_id: None,
    };
    if draft.folder_id != scheduled.id {
        let update = MailUpdate { move_to_folder_id: Some(scheduled.id), ..MailUpdate::default() };
        apply(&call.api, open.mailbox.id, &[id], update).await?;
    }

    store.set_timers(&[timer]).await?;
    answers::ok(&timer_answer(&timer))
}

pub async fn cancel_schedule(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let id = call.path_id("messageId").ok_or_else(unknown_draft)?;
    if !take_back(&call.api, &open.mailbox, id).await? {
        let detail = "The message was sent already, or it was not waiting to be sent.";
        return Err(ApiError::conflict(detail).reason("not_scheduled"));
    }

    answers::no_content()
}

pub async fn take_back(api: &Api, mailbox: &Mailbox, draft_id: Uuid) -> Result<bool, ApiError> {
    let (store, now) = (&api.storage.mail, api.clock.now());
    let was_waiting = store.delete_timers(mailbox.id, &[draft_id], MailTimerKind::Send).await? > 0;
    if !was_waiting {
        return Ok(false);
    }

    let drafts = store.ensure_role_folder(mailbox.id, MailFolderRole::Drafts, now).await?;
    let update = MailUpdate { move_to_folder_id: Some(drafts.id), ..MailUpdate::default() };
    Ok(!apply(api, mailbox.id, &[draft_id], update).await?.is_empty())
}

pub async fn send_waiting_draft(
    api: &Api,
    tenant: Tenant,
    mailbox: Mailbox,
    draft_id: Uuid,
    sender: String,
) -> Result<(), ApiError> {
    let raw = raw_of(api, mailbox.id, draft_id).await?.ok_or_else(unknown_draft)?;
    let _reservation = api.send_budget.reserve(api.settings().smtp.max_message_size)?;
    let composed = compose(api, &mailbox, request_of(draft_id, raw).await?, Purpose::Sending).await?;
    let key = format!("{MAILBOX_KEY_PREFIX}{}:later:{}", ids::compact(mailbox.id), ids::compact(draft_id));
    let mail = OutgoingMail {
        tenant,
        mailbox,
        recipients: composed.recipients,
        message: composed.content,
        draft_id: Some(draft_id),
        original: composed.original,
        received_header: Vec::new(),
        remote_address: None,
        authenticated: Some(sender),
        idempotency: Some(IdempotencyKey { key, fingerprint: None, lifetime: None }),
    };
    match api.mailbox_sender.send(mail).await {
        Ok(MailSent::Queued(_) | MailSent::AlreadyQueued { .. }) => Ok(()),
        Err(MailSendError::Refused(refusal)) => Err(refused(refusal, api.clock.now())),
        Err(MailSendError::Failed(error)) => Err(error.into()),
    }
}

async fn request_of(draft_id: Uuid, raw: Bytes) -> Result<ComposeRequest, ApiError> {
    run_where_it_fits(raw.len(), move || Ok(ComposeRequest::of_draft(draft_id, &raw))).await
}

pub fn later_time(text: &str, field: &'static str, now: OffsetDateTime) -> Result<OffsetDateTime, ApiError> {
    let time = parse_time(text).ok_or_else(|| ApiError::invalid(field, "Write a time like 2027-01-31T08:00:00Z."))?;
    if time <= now || time - now > LONGEST_WAIT {
        return Err(ApiError::invalid(field, "Must be in the future, at most one year from now."));
    }

    Ok(time)
}

fn timer_answer(timer: &MailTimer) -> TimerAnswer {
    TimerAnswer {
        message_id: ids::compact(timer.message_id),
        kind: timer.kind.name(),
        due_at: timestamps::iso_milliseconds(timer.due_at),
    }
}
