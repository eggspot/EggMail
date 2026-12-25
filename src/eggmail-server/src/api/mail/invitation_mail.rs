use eggmail_calendar::invitation::{Method, message_for};
use eggmail_calendar::{Answer as Reply, CalendarObject, Event, EventTime};
use eggmail_mime::builder::CalendarBody;
use eggmail_storage::records::{Mailbox, MailboxPermission};
use serde::Deserialize;
use uuid::Uuid;

use super::compose::{ComposeRequest, Purpose, compose};
use super::sending::refused;
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::mailboxes::sending::{MailSendError, OutgoingMail};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    En,
    Vi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occasion {
    New,
    Changed,
    Cancelled,
    Answered(Reply),
}

impl Language {
    fn title(self, occasion: Occasion) -> &'static str {
        match (self, occasion) {
            (Self::En, Occasion::New) => "Invitation",
            (Self::En, Occasion::Changed) => "Updated invitation",
            (Self::En, Occasion::Cancelled) => "Cancelled",
            (Self::En, Occasion::Answered(Reply::Accepted)) => "Accepted",
            (Self::En, Occasion::Answered(Reply::Tentative)) => "Maybe",
            (Self::En, Occasion::Answered(_)) => "Declined",
            (Self::Vi, Occasion::New) => "Lời mời",
            (Self::Vi, Occasion::Changed) => "Lời mời đã thay đổi",
            (Self::Vi, Occasion::Cancelled) => "Đã hủy",
            (Self::Vi, Occasion::Answered(Reply::Accepted)) => "Đồng ý tham gia",
            (Self::Vi, Occasion::Answered(Reply::Tentative)) => "Có thể tham gia",
            (Self::Vi, Occasion::Answered(_)) => "Từ chối tham gia",
        }
    }

    fn labels(self) -> [&'static str; 4] {
        match self {
            Self::En => ["When", "Where", "Organizer", "(no title)"],
            Self::Vi => ["Thời gian", "Địa điểm", "Người tổ chức", "(không có tiêu đề)"],
        }
    }
}

pub async fn send_about(
    call: &Call,
    person: &Person,
    mailbox: &Mailbox,
    object: &CalendarObject,
    recipients: Vec<String>,
    occasion: Occasion,
    language: Language,
) -> Result<(), ApiError> {
    if recipients.is_empty() {
        return Ok(());
    }

    let method = match occasion {
        Occasion::New | Occasion::Changed => Method::Request,
        Occasion::Cancelled => Method::Cancel,
        Occasion::Answered(_) => Method::Reply,
    };
    let event = object.main();
    let [_, _, _, no_title] = language.labels();
    let summary = event.summary.as_deref().unwrap_or(no_title);
    let title: String = summary.chars().filter(|character| !character.is_control()).collect();
    let request = ComposeRequest {
        to: Some(recipients),
        subject: Some(format!("{}: {title}", language.title(occasion))),
        text: Some(described(event, language)),
        calendar: Some(CalendarBody {
            method: method.name().to_owned(),
            content: message_for(object, method).to_text(),
        }),
        ..ComposeRequest::default()
    };
    let composed = compose(&call.api, mailbox, request, Purpose::Sending).await?;
    let mail = OutgoingMail {
        tenant: person.tenant.clone(),
        mailbox: mailbox.clone(),
        recipients: composed.recipients,
        message: composed.content,
        draft_id: None,
        original: None,
        received_header: Vec::new(),
        remote_address: Some(call.client.address.to_string()),
        authenticated: Some(person.user_name.clone()),
        idempotency: None,
    };
    match call.api.mailbox_sender.send(mail).await {
        Ok(_) => Ok(()),
        Err(MailSendError::Refused(refusal)) => Err(refused(refusal, call.api.clock.now())),
        Err(MailSendError::Failed(error)) => Err(error.into()),
    }
}

fn described(event: &Event, language: Language) -> String {
    let [when, place, organizer, no_title] = language.labels();
    let mut text = format!("{}\n\n", event.summary.as_deref().unwrap_or(no_title));
    text.push_str(&format!("{when}: {}\n", written_time(event)));
    if let Some(location) = &event.location {
        text.push_str(&format!("{place}: {location}\n"));
    }

    if let Some(party) = &event.organizer {
        text.push_str(&format!("{organizer}: {}\n", party.name.as_deref().unwrap_or(&party.address)));
    }

    if let Some(description) = &event.description {
        text.push_str(&format!("\n{description}\n"));
    }

    text
}

fn written_time(event: &Event) -> String {
    let (start, end) = (event.start.local(), event.end.local());
    if event.start.is_date() {
        let last = end.date().previous_day().unwrap_or(end.date()).max(start.date());
        return if last == start.date() { start.date().to_string() } else { format!("{} – {last}", start.date()) };
    }

    let clock = |at: time::PrimitiveDateTime| format!("{:02}:{:02}", at.hour(), at.minute());
    let until = if end.date() == start.date() { clock(end) } else { format!("{} {}", end.date(), clock(end)) };
    let zone = match &event.start {
        EventTime::Utc(_) => "UTC",
        start => start.zone().unwrap_or_default(),
    };
    format!("{} {} – {until} ({zone})", start.date(), clock(start)).replace(" ()", "")
}

pub async fn mailbox_to_write_from(
    call: &Call,
    person: &Person,
    wanted: Option<Uuid>,
) -> Result<Option<Mailbox>, ApiError> {
    let memberships = call.api.storage.config.mailboxes_of_user(person.user_id).await?;
    let mut usable = memberships.into_iter().filter(|membership| {
        membership.mailbox.tenant_id == person.tenant.id
            && membership.permission.includes(MailboxPermission::Send)
            && wanted.is_none_or(|wanted| membership.mailbox.id == wanted)
    });
    let found = usable.next().map(|membership| membership.mailbox);
    if wanted.is_some() && found.is_none() {
        return Err(ApiError::invalid("mailboxId", "You cannot write from this mailbox."));
    }

    Ok(found)
}
