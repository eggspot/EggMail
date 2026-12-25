use bytes::Bytes;
use eggmail_core::ids;
use eggmail_mime::structure::find_part;
use eggmail_mime::{AddressEntry, AttachmentInfo, ExtractedContent, MimeMessage};
use eggmail_storage::records::{MailFlags, MailMessage, MailMessageKind, MailboxPermission};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use super::attachments::{AttachmentAnswer, attachments_of};
use super::compose::RECEIPT_TO;
use super::draft_state::DraftState;
use super::receipts::receipt_asked_by;
use super::summaries::{DeliveryAnswer, MessageSummary, addresses_of, delivery_of};
use super::unsubscribing::Unsubscribe;
use crate::api::Api;
use crate::api::answers::{self, Answer};
use crate::api::background::run_where_it_fits;
use crate::api::call::Call;
use crate::api::downloads::{BINARY, Download, EMAIL_MESSAGE};
use crate::api::errors::ApiError;
use crate::inbound::message_content::download_name;
use crate::mailboxes::invitations::invitation_in;
use crate::mailboxes::received_verdict::ReceivedVerdict;

const MAX_SHOWN_BODY_BYTES: usize = 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MessageAnswer {
    #[serde(flatten)]
    summary: MessageSummary,
    sender: Option<AddressEntry>,
    reply_to: Vec<AddressEntry>,
    to: Vec<AddressEntry>,
    cc: Vec<AddressEntry>,
    bcc: Vec<AddressEntry>,
    message_id: Option<String>,
    in_reply_to: Option<String>,
    references: Vec<String>,
    text: Option<String>,
    html: Option<String>,
    is_truncated: bool,
    attachments: Vec<AttachmentAnswer>,
    verdict: Option<ReceivedVerdict>,
    delivery: Option<DeliveryAnswer>,
    draft: Option<DraftState>,
    receipt_asked_by: Option<String>,
    asks_for_receipt: bool,
    unsubscribe: Option<UnsubscribeAnswer>,
    has_invitation: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnsubscribeAnswer {
    is_one_click: bool,
    mailto: Option<String>,
    page: Option<String>,
}

impl UnsubscribeAnswer {
    fn of(unsubscribe: Unsubscribe) -> Self {
        let page = unsubscribe.page.map(String::from);
        Self { is_one_click: unsubscribe.is_one_click, mailto: unsubscribe.address, page }
    }
}

pub async fn show(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let id = call.path_id("messageId").ok_or_else(unknown_message)?;
    let message = call.api.storage.mail.message(open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let raw = raw_of(&call.api, open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let now = call.api.clock.now();
    let answer = run_where_it_fits(raw.len(), move || Ok(message_answer(message, &raw, now))).await?;
    answers::ok(&answer)
}

fn message_answer(message: MailMessage, raw: &[u8], now: OffsetDateTime) -> MessageAnswer {
    let parsed = MimeMessage::parse(raw);
    let content = ExtractedContent::extract(&parsed, MAX_SHOWN_BODY_BYTES);
    let addresses = addresses_of(&message);
    let is_draft = message.flags.contains(MailFlags::DRAFT);
    let references = message.reference_ids.as_deref().unwrap_or_default();
    MessageAnswer {
        summary: MessageSummary::of(&message, now),
        sender: addresses.sender.into_iter().next(),
        reply_to: addresses.reply_to,
        to: addresses.to,
        cc: addresses.cc,
        bcc: addresses.bcc,
        references: references.split_whitespace().map(str::to_owned).collect(),
        is_truncated: content.is_truncated(),
        text: content.text_body.map(|text| text.into_owned()),
        html: content.html_body.map(|html| html.into_owned()),
        attachments: attachments_of(&parsed),
        verdict: message.verdict_json.as_deref().map(|json| ReceivedVerdict::of_json(Some(json))),
        delivery: delivery_of(&message, now),
        receipt_asked_by: receipt_asked_by(&message, &parsed),
        asks_for_receipt: is_draft && parsed.headers().first_named(RECEIPT_TO).is_some(),
        unsubscribe: Unsubscribe::of(parsed.headers())
            .filter(|_| message.kind == MailMessageKind::Received)
            .map(UnsubscribeAnswer::of),
        has_invitation: !is_draft && invitation_in(raw).is_some(),
        draft: is_draft.then(|| DraftState::of(parsed.headers(), parsed.limits())),
        message_id: message.message_id_header,
        in_reply_to: message.in_reply_to,
    }
}

pub async fn raw(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let id = call.path_id("messageId").ok_or_else(unknown_message)?;
    let download = Download {
        content: raw_of(&call.api, open.mailbox.id, id).await?.ok_or_else(unknown_message)?,
        content_type: EMAIL_MESSAGE,
        file_name: format!("{}.eml", ids::compact(id)),
        original_content_type: None,
    };
    download.into_answer()
}

pub async fn attachment(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let id = call.path_id("messageId").ok_or_else(unknown_message)?;
    let raw = raw_of(&call.api, open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let section = call.path_value("section").to_owned();
    run_where_it_fits(raw.len(), move || download_of(&raw, &section)).await?.into_answer()
}

fn download_of(raw: &[u8], section: &str) -> Result<Download, ApiError> {
    let message = MimeMessage::parse(raw);
    let part = find_part(&message, section).filter(|part| !part.is_multipart());
    let part = part.ok_or_else(|| ApiError::not_found("Attachment not found."))?;
    let info = AttachmentInfo::of(part);
    Ok(Download {
        content: Bytes::from(part.decoded_body().into_owned()),
        content_type: BINARY,
        file_name: download_name(info.file_name.as_deref(), &format!("attachment-{section}")),
        original_content_type: Some(info.content_type),
    })
}

pub async fn raw_of(api: &Api, mailbox_id: Uuid, message_id: Uuid) -> Result<Option<Bytes>, ApiError> {
    match api.storage.mail.body(mailbox_id, message_id).await? {
        Some(body) => Ok(Some(api.bodies.read(body.content).await?)),
        None => Ok(None),
    }
}

pub fn unknown_message() -> ApiError {
    ApiError::not_found("Message not found.")
}
