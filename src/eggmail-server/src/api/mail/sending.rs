use eggmail_core::ids;
use eggmail_storage::records::{IdempotencyKey, MailMessage, MailboxPermission};
use http::HeaderValue;
use serde::Serialize;
use time::{Duration, OffsetDateTime, Time};
use uuid::Uuid;

use super::access::{full, suspended};
use super::compose::{ComposeRequest, Purpose, compose};
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::json::Id;
use crate::api::send_budget::Reservation;
use crate::api::sending::{IDEMPOTENT_REPLAYED, MAILBOX_KEY_PREFIX, idempotency_key, key_used_differently, reserve};
use crate::mailboxes::sending::{MailSendError, MailSendRefusal, MailSent, OutgoingMail};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SentAnswer {
    id: Option<String>,
    thread_id: Option<String>,
    status: &'static str,
}

pub async fn send(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let key = idempotency_key(call.headers())?;
    let reservation = reserve(&call)?;
    let request = call.read_message::<ComposeRequest>().await?;
    let fingerprint = format!("mail\n{}", request.digest);
    let key = key.map(|key| format!("{MAILBOX_KEY_PREFIX}{}:{key}", ids::compact(open.mailbox.id)));
    if let Some(key) = &key {
        let used = call.api.storage.queue.used_idempotency_key(open.person.tenant.id, key).await?;
        if let Some(used) = used {
            return replayed(&call, open.mailbox.id, used.message_id, used.fingerprint, &fingerprint).await;
        }
    }

    let _reservation = with_room_for_attachments(&call, reservation, &request.value)?;
    let draft_id = request.value.draft_id.map(|Id(id)| id);
    let composed = compose(&call.api, &open.mailbox, request.value, Purpose::Sending).await?;
    let mail = OutgoingMail {
        tenant: open.person.tenant,
        mailbox: open.mailbox.clone(),
        recipients: composed.recipients,
        message: composed.content,
        draft_id,
        original: composed.original,
        received_header: Vec::new(),
        remote_address: Some(call.client.address.to_string()),
        authenticated: Some(open.person.user_name),
        idempotency: key.map(|key| IdempotencyKey { key, fingerprint: Some(fingerprint.clone()), lifetime: None }),
    };
    match call.api.mailbox_sender.send(mail).await {
        Ok(MailSent::Queued(copy)) => queued(Some(&copy)),
        Ok(MailSent::AlreadyQueued { outbound_message_id, fingerprint: earlier }) => {
            replayed(&call, open.mailbox.id, outbound_message_id, earlier, &fingerprint).await
        }
        Err(MailSendError::Failed(error)) => Err(error.into()),
        Err(MailSendError::Refused(refusal)) => Err(refused(refusal, call.api.clock.now())),
    }
}

pub fn with_room_for_attachments<'c>(
    call: &'c Call,
    reservation: Reservation<'c>,
    request: &ComposeRequest,
) -> Result<Reservation<'c>, ApiError> {
    if !request.has_attachments() {
        return Ok(reservation);
    }

    drop(reservation);
    call.api.send_budget.reserve(call.api.settings().smtp.max_message_size)
}

async fn replayed(
    call: &Call,
    mailbox_id: Uuid,
    outbound_message_id: Uuid,
    earlier: Option<String>,
    fingerprint: &str,
) -> Answer {
    if earlier.is_some_and(|earlier| earlier != fingerprint) {
        return Err(key_used_differently());
    }

    let copy = call.api.storage.mail.sent_message(mailbox_id, outbound_message_id).await?;
    let mut answer = queued(copy.as_ref())?;
    answer.headers_mut().insert(IDEMPOTENT_REPLAYED, HeaderValue::from_static("true"));
    Ok(answer)
}

pub fn queued(copy: Option<&MailMessage>) -> Answer {
    answers::accepted(&SentAnswer {
        id: copy.map(|copy| ids::compact(copy.id)),
        thread_id: copy.map(|copy| ids::compact(copy.thread_id)),
        status: "queued",
    })
}

pub fn refused(refusal: MailSendRefusal, now: OffsetDateTime) -> ApiError {
    match refusal {
        MailSendRefusal::MailboxNotActive => suspended(),
        MailSendRefusal::MailboxFull => full(),
        MailSendRefusal::NotAllowedByCompany(text) => {
            ApiError::forbidden(format!("Your company does not let this message out: {text}")).reason("company_rule")
        }
        MailSendRefusal::CannotBeCheckedNow => {
            ApiError::not_ready("The message could not be checked for viruses. Try again in a few minutes.")
        }
        MailSendRefusal::SenderIsNotTheMailbox => {
            ApiError::invalid("from", "Must be the address of the mailbox or one of its aliases.")
        }
        MailSendRefusal::MailboxMayNotSend => {
            ApiError::forbidden("This mailbox receives mail but may not send it.").reason("sending_not_allowed")
        }
        MailSendRefusal::DailyLimitReached { limit } => {
            let detail = "The mailbox has written to as many recipients as it may in one day.";
            ApiError::rate_limited(detail, until_next_day(now)).reason("daily_limit").with("limit", limit)
        }
        MailSendRefusal::Message(refusal) => refusal.into(),
    }
}

pub fn until_next_day(now: OffsetDateTime) -> std::time::Duration {
    let since_midnight = now - now.replace_time(Time::MIDNIGHT);
    (Duration::DAY - since_midnight).unsigned_abs()
}
