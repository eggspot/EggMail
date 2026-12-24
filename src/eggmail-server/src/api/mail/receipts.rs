use eggmail_core::EmailAddress;
use eggmail_dsn::ReadReceipt;
use eggmail_mime::{Mailbox as Address, MimeMessage};
use eggmail_storage::records::{MailFlags, MailMessage, MailMessageKind, MailUpdate, MailboxPermission};
use serde::Deserialize;

use super::compose::RECEIPT_TO;
use super::messages::{raw_of, unknown_message};
use super::organizing::apply;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::ApiError;

pub const ANSWERED: &str = "$mdnsent";
const PROGRAM: &str = "EggMail";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReceiptRequest {
    is_sent: bool,
}

pub async fn answer(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let id = call.path_id("messageId").ok_or_else(unknown_message)?;
    let request: ReceiptRequest = call.read().await?;
    let message = call.api.storage.mail.message(open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let raw = raw_of(&call.api, open.mailbox.id, id).await?.ok_or_else(unknown_message)?;
    let asked_by = receipt_asked_by(&message, &MimeMessage::parse(&raw));
    let to = asked_by.and_then(|address| EmailAddress::parse(&address, true).ok()).ok_or_else(|| {
        ApiError::conflict("Nobody asked for a receipt for this message, or it is answered.").reason("no_receipt_asked")
    })?;
    let mark = MailUpdate { add_keywords: vec![ANSWERED.to_owned()], ..MailUpdate::default() };
    apply(&call.api, open.mailbox.id, &[id], mark).await?;
    if request.is_sent {
        let receipt = ReadReceipt {
            reporting_program: format!("{}; {PROGRAM}", call.api.settings().host_name),
            reader: EmailAddress::parse(&open.mailbox.address, true).map_err(ApiError::failed)?,
            to: to.clone(),
            original_message_id: message.message_id_header,
            original_subject: message.subject,
            read_at: call.api.clock.now(),
            token: None,
        };
        call.api.deliveries.replies().send(&open.mailbox, to, receipt.to_bytes()).await?;
    }

    answers::no_content()
}

pub fn receipt_asked_by(message: &MailMessage, parsed: &MimeMessage<'_>) -> Option<String> {
    let is_answered = message.keywords.split_whitespace().any(|keyword| keyword == ANSWERED);
    if message.kind != MailMessageKind::Received || is_answered || message.flags.contains(MailFlags::DRAFT) {
        return None;
    }

    let asked = parsed.headers().first_named(RECEIPT_TO)?.value().trim().to_owned();
    let address = Address::parse(&asked)?.address()?.to_string();
    (!address.is_empty()).then_some(address)
}
