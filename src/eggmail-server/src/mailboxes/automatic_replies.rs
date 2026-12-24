use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::{EmailAddress, ids};
use eggmail_mime::builder::{MessageBuilder, MessageBuilderOptions};
use eggmail_mime::{HeaderId, HeaderList, Mailbox as MailAddress, inspection};
use eggmail_storage::Storage;
use eggmail_storage::records::{AcceptedMessage, AcceptedRecipient, Mailbox, MessageSource};
use time::OffsetDateTime;

use super::mail_content::MailContent;
use super::own_addresses::OwnAddresses;
use super::preferences::AutoReply;
use crate::error::{Result, ServerError};
use crate::ingest::Wake;
use crate::protection::CompanyRules;

const BETWEEN_REPLIES: Duration = Duration::from_hours(7 * 24);
const LIFETIME: Duration = Duration::from_hours(24);
const NOT_PEOPLE: [&str; 8] =
    ["mailer-daemon", "postmaster", "noreply", "no-reply", "donotreply", "do-not-reply", "bounce", "bounces"];
const LIST_HEADERS: [&str; 5] = ["List-Id", "List-Unsubscribe", "List-Post", "X-Auto-Response-Suppress", "Feedback-ID"];

#[derive(Clone)]
pub struct AutomaticReplies {
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
    wake_delivery: Wake,
}

impl AutomaticReplies {
    pub fn new(storage: Arc<Storage>, clock: Arc<dyn Clock>, wake_delivery: Wake) -> Self {
        Self { storage, clock, wake_delivery }
    }

    pub async fn answer(
        &self,
        mailbox: &Mailbox,
        reply: &AutoReply,
        content: &MailContent,
        sender: &str,
        company: &CompanyRules,
    ) -> Result<bool> {
        let now = self.clock.now();
        if !reply.is_active(now) || (reply.only_company && !company.is_own_domain(sender)) {
            return Ok(false);
        }

        let own = OwnAddresses::of(&self.storage.config, mailbox.id).await?;
        if !is_from_a_person(content, sender) || own.contains(sender) || !is_written_to(content, &own) {
            return Ok(false);
        }

        let (Ok(to), Ok(from)) = (EmailAddress::parse(sender, true), EmailAddress::parse(&mailbox.address, true))
        else {
            return Ok(false);
        };
        if self.storage.config.is_suppressed(mailbox.tenant_id, sender).await?
            || !self.storage.mail.may_auto_reply(mailbox.id, sender, now - BETWEEN_REPLIES, now).await?
        {
            return Ok(false);
        }

        let raw = self.written(mailbox, reply, content, &from, &to)?;
        self.queue(mailbox, from, to, raw, now).await?;
        (self.wake_delivery)();
        Ok(true)
    }

    fn written(
        &self,
        mailbox: &Mailbox,
        reply: &AutoReply,
        content: &MailContent,
        from: &EmailAddress,
        to: &EmailAddress,
    ) -> Result<Vec<u8>> {
        let failed = |error: eggmail_mime::MimeError| {
            ServerError::new("an automatic reply could not be written").caused_by(error)
        };
        let mut mail = MessageBuilder::new(MessageBuilderOptions {
            message_id_domain: from.domain().to_owned(),
            clock: Arc::clone(&self.clock),
            allow_utf8_headers: from.is_international() || to.is_international(),
            ..MessageBuilderOptions::default()
        });
        let name = Some(mailbox.display_name.trim()).filter(|name| !name.is_empty());
        mail.from = Some(MailAddress::new(name, from.clone()).map_err(failed)?);
        mail.to = vec![MailAddress::new(None, to.clone()).map_err(failed)?];
        let subject = reply.subject.trim();
        let answered = content.subject.as_deref().unwrap_or_default();
        mail.subject = Some(if subject.is_empty() { format!("Re: {answered}") } else { subject.to_owned() });
        mail.text_body = Some(reply.text.clone());
        mail.add_header("Auto-Submitted", "auto-replied").map_err(failed)?;
        mail.add_header("X-Auto-Response-Suppress", "All").map_err(failed)?;
        if let Some(id) = &content.message_id_header {
            mail.in_reply_to = Some(id.clone());
            mail.references = vec![id.clone()];
        }

        Ok(mail.build().map_err(failed)?.content)
    }

    async fn queue(
        &self,
        mailbox: &Mailbox,
        from: EmailAddress,
        to: EmailAddress,
        raw: Vec<u8>,
        now: OffsetDateTime,
    ) -> Result<()> {
        let domain = from.domain().to_lowercase();
        let accepted = AcceptedMessage {
            message_id: ids::new_id_at(now),
            tenant_id: mailbox.tenant_id,
            source: MessageSource::System,
            envelope_from: from,
            recipients: vec![AcceptedRecipient { delivery_id: ids::new_id_at(now), address: to }],
            headers_utf8: inspection::has_valid_utf8_headers(&raw),
            raw: raw.into(),
            received_at: now,
            expires_at: now + LIFETIME,
            idempotency: None,
            remote_address: None,
            authenticated: None,
            content: None,
            retain_raw: false,
            sending_domain: Some(domain),
            sending_domain_id: Some(mailbox.domain_id),
            message_id_header: None,
            tags: Vec::new(),
        };
        self.storage.queue.accept(accepted).await?;
        Ok(())
    }
}

fn is_from_a_person(content: &MailContent, sender: &str) -> bool {
    let Some((local_part, _)) = sender.rsplit_once('@') else {
        return false;
    };
    let local_part = local_part.to_lowercase();
    if NOT_PEOPLE.iter().any(|name| local_part == *name || local_part.starts_with(&format!("{name}+"))) {
        return false;
    }

    let headers = HeaderList::parse(&content.raw);
    let is_automatic = headers
        .first_named("Auto-Submitted")
        .is_some_and(|header| !header.value().trim().to_lowercase().starts_with("no"));
    let is_bulk = headers.first_named("Precedence").is_some_and(|header| {
        matches!(header.value().trim().to_lowercase().as_str(), "bulk" | "junk" | "list" | "auto_reply")
    });
    let is_list = LIST_HEADERS.iter().any(|name| headers.first_named(name).is_some());
    let is_report = headers
        .first_value(HeaderId::ContentType)
        .is_some_and(|content_type| content_type.trim().to_lowercase().starts_with("multipart/report"));
    !is_automatic && !is_bulk && !is_list && !is_report
}

fn is_written_to(content: &MailContent, own: &OwnAddresses) -> bool {
    content.addresses.recipients().any(|entry| own.contains(&entry.address))
}
