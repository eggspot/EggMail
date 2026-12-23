use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::mailboxes::mail_content::{MailContent, Placement};
use eggmail_server::mailboxes::quotas::MailboxQuotas;
use eggmail_server::platform_events::PlatformEvents;
use eggmail_storage::records::{
    MailDestination, MailFlags, MailFolder, MailFolderRole, MailMessage, MailMessageKind, MailStoreResult, MailUids,
    Mailbox, StoredBody, Tenant,
};

use crate::mailbox_purge::mailbox_of;
use crate::stores::TestStore;

const DEFAULT_QUOTA_BYTES: i64 = 1024 * 1024 * 1024;

impl TestStore {
    pub(crate) fn quotas(&self, platform: PlatformEvents) -> MailboxQuotas {
        MailboxQuotas::new(Arc::clone(&self.storage), platform, self.log.clone(), DEFAULT_QUOTA_BYTES)
    }

    pub(crate) async fn limit_tenant(&self, tenant: &Tenant, quota_bytes: i64) {
        let limited = Tenant { quota_bytes: Some(quota_bytes), ..tenant.clone() };
        self.config.upsert_tenant(&limited).await.expect("the tenant is saved");
    }

    pub(crate) async fn open_mailbox(&self, tenant: &Tenant, address: &str, aliases: &[&str]) -> Mailbox {
        self.save_mailbox(mailbox_of(tenant, address), aliases).await
    }

    pub(crate) async fn save_mailbox(&self, mailbox: Mailbox, aliases: &[&str]) -> Mailbox {
        let aliases: Vec<_> = aliases.iter().map(|alias| (*alias).to_owned()).collect();
        self.config.add_mailbox(&mailbox, &aliases, &[]).await.expect("the mailbox is added");
        let saved = self.config.mailbox(mailbox.id).await.expect("the mailboxes are readable");
        saved.expect("the mailbox is there")
    }

    pub(crate) async fn change_mailbox(&self, mailbox: &Mailbox, change: impl FnOnce(&mut Mailbox)) -> Mailbox {
        let mut changed = mailbox.clone();
        change(&mut changed);
        assert!(self.config.update_mailbox(&changed).await.expect("the mailbox is changed"), "{}", mailbox.address);
        changed
    }

    pub(crate) async fn folder_of(&self, mailbox: &Mailbox, role: MailFolderRole) -> Option<MailFolder> {
        let folders = self.mail.folders(mailbox.id).await.expect("the folders are readable");
        folders.into_iter().find(|folder| folder.role == role)
    }

    pub(crate) async fn mail_in(&self, mailbox: &Mailbox, role: MailFolderRole) -> Vec<MailMessage> {
        let Some(folder) = self.folder_of(mailbox, role).await else {
            return Vec::new();
        };
        let messages = self.mail.folder_messages(mailbox.id, folder.id, &MailUids::ALL, 0, 200).await;
        messages.expect("the folder is readable")
    }

    pub(crate) async fn mail_text(&self, message: &MailMessage) -> String {
        let body = self.mail.body(message.mailbox_id, message.id).await.expect("the body is readable");
        match body.expect("the body is kept").content {
            StoredBody::Inline(raw) => String::from_utf8(raw.to_vec()).expect("the message is UTF-8"),
            StoredBody::InObjectStorage { object_key } => panic!("the body is not in the database but at {object_key}"),
        }
    }

    pub(crate) async fn add_mail(
        &self,
        mailbox: &Mailbox,
        folder: MailFolderRole,
        flags: MailFlags,
        text: &str,
    ) -> MailMessage {
        let now = self.now();
        self.mail.ensure_mailbox(mailbox.tenant_id, mailbox.id, now).await.expect("the folders are created");
        let is_draft = flags.contains(MailFlags::DRAFT);
        let placement = Placement {
            destination: MailDestination::Role(folder),
            kind: if is_draft { MailMessageKind::Draft } else { MailMessageKind::Received },
            flags,
            received_at: now,
        };
        let content = MailContent::read(Bytes::from(text.to_owned()));
        let message = content.for_mailbox(ids::new_id_at(now), mailbox, placement);
        let stored = self.mail.add(vec![message]).await.expect("the message is answered").pop();
        match stored {
            Some(MailStoreResult::Stored(stored)) => *stored,
            other => panic!("the message is not stored: {other:?}"),
        }
    }
}
