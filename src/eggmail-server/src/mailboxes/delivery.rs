use std::sync::Arc;

use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::Storage;
use eggmail_storage::records::{
    MailDestination, MailFlags, MailFolderRole, MailMessage, MailMessageKind, MailStoreResult, Mailbox,
    NewMailMessage, Tenant,
};
use eggmail_webhooks::events::{self, NotifiedUser, ReceivedMail};
use time::OffsetDateTime;
use uuid::Uuid;

use super::mail_content::{MailContent, Placement};
use super::mail_writer::MailWriter;
use super::metrics;
use crate::error::{Result, ServerError};
use crate::platform_events::PlatformEvents;

const LOG_SOURCE: &str = "mailboxes";
const PERCENT_WORTH_A_WARNING: i64 = 90;

#[derive(Debug, Clone)]
pub struct ArrivedMail {
    pub content: MailContent,
    pub received_at: OffsetDateTime,
    pub is_spam: bool,
    pub verdict_json: Option<String>,
}

#[derive(Clone)]
pub struct MailboxDelivery {
    storage: Arc<Storage>,
    writer: MailWriter,
    platform: PlatformEvents,
    log: Arc<dyn MtaLog>,
    default_quota_bytes: i64,
}

impl MailboxDelivery {
    pub fn new(
        storage: Arc<Storage>,
        writer: MailWriter,
        platform: PlatformEvents,
        log: Arc<dyn MtaLog>,
        default_quota_bytes: i64,
    ) -> Self {
        Self { storage, writer, platform, log, default_quota_bytes }
    }

    pub fn quota_of(&self, mailbox: &Mailbox) -> i64 {
        mailbox.quota_bytes.unwrap_or(self.default_quota_bytes)
    }

    pub async fn has_room_for(&self, mailbox: &Mailbox, bytes: u64) -> Result<bool> {
        let used = self.used_bytes(mailbox).await?;
        let quota = self.quota_of(mailbox);
        let needed = i64::try_from(bytes).unwrap_or(i64::MAX);
        Ok(used < quota && used.saturating_add(needed) <= quota)
    }

    pub async fn deliver(&self, mail: &ArrivedMail, mailboxes: &[Arc<Mailbox>]) -> Result<()> {
        let to_copy = |mailbox| (ids::new_id_at(mail.received_at), mailbox);
        let copies: Vec<_> = mailboxes.iter().map(|mailbox| to_copy(&**mailbox)).collect();
        self.add_received(mail, &copies).await
    }

    pub async fn deliver_once(&self, mail: &ArrivedMail, mailbox: &Mailbox, message_id: Uuid) -> Result<()> {
        if self.storage.mail.message(mailbox.id, message_id).await?.is_some() {
            return Ok(());
        }

        self.add_received(mail, &[(message_id, mailbox)]).await
    }

    async fn add_received(&self, mail: &ArrivedMail, copies: &[(Uuid, &Mailbox)]) -> Result<()> {
        let folder = if mail.is_spam { MailFolderRole::Spam } else { MailFolderRole::Inbox };
        let placement = Placement {
            destination: MailDestination::Role(folder),
            kind: MailMessageKind::Received,
            flags: MailFlags::NONE,
            received_at: mail.received_at,
        };
        let to_message = |(id, mailbox): &(Uuid, &Mailbox)| NewMailMessage {
            verdict_json: mail.verdict_json.clone(),
            ..mail.content.for_mailbox(*id, mailbox, placement)
        };
        let results = self.writer.add(copies.iter().map(to_message).collect()).await?;
        for ((_, mailbox), result) in copies.iter().zip(results) {
            let MailStoreResult::Stored(stored) = result else {
                return Err(ServerError::new("a mailbox has no folder for the mail it receives"));
            };
            metrics::RECEIVED.add_for(&[if mail.is_spam { "spam" } else { "inbox" }], 1);
            self.announce(mailbox, &stored, !mail.is_spam).await;
        }

        Ok(())
    }

    pub async fn deliver_notice(&self, mailbox: &Mailbox, notice: NewMailMessage) -> Result<bool> {
        let results = self.writer.add(vec![notice]).await?;
        let Some(MailStoreResult::Stored(stored)) = results.into_iter().next() else {
            return Ok(false);
        };
        self.announce(mailbox, &stored, true).await;
        Ok(true)
    }

    async fn announce(&self, mailbox: &Mailbox, stored: &MailMessage, is_in_inbox: bool) {
        if !self.platform.is_enabled() {
            return;
        }

        let raised = async {
            if is_in_inbox {
                self.raise_received(mailbox, stored).await?;
            }

            self.warn_when_nearly_full(mailbox, stored.size).await
        };
        if let Err(error) = raised.await {
            let message = "the platform could not be told about new mail in a mailbox";
            self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }

    async fn raise_received(&self, mailbox: &Mailbox, stored: &MailMessage) -> Result<()> {
        let config = &self.storage.config;
        let mut users = Vec::new();
        for member in config.mailbox_members(mailbox.id).await? {
            if let Some(user) = config.dashboard_user(member.user_id).await? {
                users.push(NotifiedUser { id: user.id, external_id: user.external_id });
            }
        }

        let folders = self.storage.mail.folders(mailbox.id).await?;
        let inbox = folders.iter().find(|folder| folder.role == MailFolderRole::Inbox);
        let mail = ReceivedMail {
            message_id: stored.id,
            users: &users,
            from_name: stored.from_name.as_deref(),
            from_address: stored.from_address.as_deref().unwrap_or_default(),
            subject: stored.subject.as_deref().unwrap_or_default(),
            snippet: &stored.snippet,
            unseen: inbox.map_or(0, |inbox| inbox.unseen_count),
        };
        let draft = |tenant: &Tenant, at| events::mailbox_message_received(tenant, mailbox, &mail, at);
        self.platform.raise(mailbox.tenant_id, draft).await;
        Ok(())
    }

    async fn warn_when_nearly_full(&self, mailbox: &Mailbox, added_bytes: i64) -> Result<()> {
        let (used, quota) = (self.used_bytes(mailbox).await?, self.quota_of(mailbox));
        let is_nearly_full = |bytes: i64| bytes.saturating_mul(100) >= quota.saturating_mul(PERCENT_WORTH_A_WARNING);
        if is_nearly_full(used) && !is_nearly_full(used - added_bytes) {
            let draft = |tenant: &Tenant, at| events::mailbox_quota_warning(tenant, mailbox, used, quota, at);
            self.platform.raise(mailbox.tenant_id, draft).await;
        }

        Ok(())
    }

    async fn used_bytes(&self, mailbox: &Mailbox) -> Result<i64> {
        let usage = self.storage.mail.usage(&[mailbox.id]).await?;
        Ok(usage.first().map_or(0, |usage| usage.used_bytes))
    }
}
