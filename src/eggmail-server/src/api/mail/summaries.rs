use std::time::Duration;

use eggmail_core::{ids, timestamps};
use eggmail_mime::{AddressEntry, MessageAddresses};
use eggmail_storage::records::{MailFlags, MailMessage};
use serde::Serialize;
use time::OffsetDateTime;

use crate::api::answers::optional_time;
use crate::mailboxes::received_verdict::ReceivedVerdict;
use crate::mailboxes::sent_delivery::{RecipientDelivery, SentDelivery, SentState};

const SHOWN_RECIPIENTS: usize = 5;
const LONGEST_SENDING: Duration = Duration::from_mins(15);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSummary {
    pub id: String,
    thread_id: String,
    folder_id: String,
    kind: &'static str,
    received_at: String,
    sent_at: Option<String>,
    subject: Option<String>,
    from: Option<AddressEntry>,
    recipients: Vec<AddressEntry>,
    recipient_count: usize,
    snippet: String,
    size: i64,
    is_seen: bool,
    is_flagged: bool,
    is_answered: bool,
    is_forwarded: bool,
    is_draft: bool,
    attachment_count: i64,
    delivery_state: Option<&'static str>,
    keywords: Vec<String>,
    is_external: bool,
    change_sequence: i64,
}

#[derive(Serialize)]
pub struct DeliveryAnswer {
    pub state: &'static str,
    recipients: Vec<RecipientDelivery>,
}

impl MessageSummary {
    pub fn of(message: &MailMessage, now: OffsetDateTime) -> Self {
        let addresses = addresses_of(message);
        let is = |flag| message.flags.contains(flag);
        Self {
            id: ids::compact(message.id),
            thread_id: ids::compact(message.thread_id),
            folder_id: ids::compact(message.folder_id),
            kind: message.kind.name(),
            received_at: timestamps::iso_milliseconds(message.received_at),
            sent_at: optional_time(message.sent_at),
            subject: message.subject.clone(),
            from: message.from_address.clone().map(|address| AddressEntry { name: message.from_name.clone(), address }),
            recipients: addresses.recipients().take(SHOWN_RECIPIENTS).cloned().collect(),
            recipient_count: addresses.recipients().count(),
            snippet: message.snippet.clone(),
            size: message.size,
            is_seen: is(MailFlags::SEEN),
            is_flagged: is(MailFlags::FLAGGED),
            is_answered: is(MailFlags::ANSWERED),
            is_forwarded: is(MailFlags::FORWARDED),
            is_draft: is(MailFlags::DRAFT),
            attachment_count: message.attachment_count,
            delivery_state: delivery_of(message, now).map(|delivery| delivery.state),
            keywords: message.keywords.split_whitespace().map(str::to_owned).collect(),
            is_external: ReceivedVerdict::of_json(message.verdict_json.as_deref()).is_external,
            change_sequence: message.change_sequence,
        }
    }

    pub fn of_all(messages: &[MailMessage], now: OffsetDateTime) -> Vec<Self> {
        messages.iter().map(|message| Self::of(message, now)).collect()
    }
}

pub fn addresses_of(message: &MailMessage) -> MessageAddresses {
    serde_json::from_str(&message.addresses_json).unwrap_or_default()
}

pub fn delivery_of(message: &MailMessage, now: OffsetDateTime) -> Option<DeliveryAnswer> {
    let delivery = SentDelivery::of_json(Some(message.delivery_json.as_deref()?));
    let state = match delivery.state() {
        SentState::Sending if now - message.received_at > LONGEST_SENDING => SentState::Failed,
        state => state,
    };
    Some(DeliveryAnswer { state: state.name(), recipients: delivery.recipients })
}
