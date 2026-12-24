use time::OffsetDateTime;
use uuid::Uuid;

use super::open_mailbox::OpenMailbox;
use super::{MailStore, name_key};
use crate::engine::{SqlBuilder, Value, values};
use crate::error::{Result, StorageError};
use crate::records::{
    MailDestination, MailFolder, MailFolderRole, MailLabel, MailRule, MailTemplate, MailTimer, MailTimerKind,
    MailboxPreference,
};
use crate::stores::stored::{self, Stored};

const MAX_DUE: usize = 200;

impl MailStore {
    pub async fn rules(&self, mailbox_id: Uuid) -> Result<Vec<MailRule>> {
        self.all_of("WHERE mailbox_id = $1 ORDER BY sort_order, id", values![mailbox_id].into()).await
    }

    pub async fn set_rule(&self, rule: &MailRule) -> Result<()> {
        self.set(rule.clone()).await
    }

    pub async fn delete_rule(&self, mailbox_id: Uuid, id: Uuid) -> Result<bool> {
        self.delete_one("DELETE FROM mail_rule WHERE mailbox_id = $1 AND id = $2", mailbox_id, id).await
    }

    pub async fn preference(&self, mailbox_id: Uuid) -> Result<Option<MailboxPreference>> {
        let mut found = self.all_of("WHERE mailbox_id = $1", values![mailbox_id].into()).await?;
        Ok(found.pop())
    }

    pub async fn set_preference(&self, preference: &MailboxPreference) -> Result<()> {
        self.set(preference.clone()).await
    }

    pub async fn may_auto_reply(
        &self,
        mailbox_id: Uuid,
        address: &str,
        not_since: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<bool> {
        self.write(
            (mailbox_id, address.to_lowercase(), not_since, now),
            |session, (mailbox_id, address, since, now)| {
                Box::pin(async move {
                    let sql = "INSERT INTO auto_reply_sent (mailbox_id, address, sent_at) VALUES ($1, $2, $3) \
                    ON CONFLICT (mailbox_id, address) DO UPDATE SET sent_at = excluded.sent_at \
                    WHERE auto_reply_sent.sent_at <= $4";
                    Ok(session.execute(sql, &values![*mailbox_id, address, *now, *since]).await? > 0)
                })
            },
        )
        .await
    }

    pub async fn forget_auto_replies(&self, mailbox_id: Uuid) -> Result<()> {
        self.write(mailbox_id, |session, mailbox_id| {
            Box::pin(async move {
                let sql = "DELETE FROM auto_reply_sent WHERE mailbox_id = $1";
                session.execute(sql, &values![*mailbox_id]).await.map(drop)
            })
        })
        .await
    }

    pub async fn labels(&self, mailbox_id: Uuid) -> Result<Vec<MailLabel>> {
        let mut labels: Vec<MailLabel> = self.all_of("WHERE mailbox_id = $1", values![mailbox_id].into()).await?;
        labels.sort_by_cached_key(|label| (name_key(&label.name), label.id));
        Ok(labels)
    }

    pub async fn set_label(&self, label: &MailLabel) -> Result<()> {
        self.set(label.clone()).await
    }

    pub async fn delete_label(&self, mailbox_id: Uuid, id: Uuid) -> Result<bool> {
        self.delete_one("DELETE FROM mail_label WHERE mailbox_id = $1 AND id = $2", mailbox_id, id).await
    }

    pub async fn templates(&self, mailbox_id: Uuid) -> Result<Vec<MailTemplate>> {
        let mut templates: Vec<MailTemplate> = self.all_of("WHERE mailbox_id = $1", values![mailbox_id].into()).await?;
        templates.sort_by_cached_key(|template| (name_key(&template.name), template.id));
        Ok(templates)
    }

    pub async fn set_template(&self, template: &MailTemplate) -> Result<()> {
        self.set(template.clone()).await
    }

    pub async fn delete_template(&self, mailbox_id: Uuid, id: Uuid) -> Result<bool> {
        self.delete_one("DELETE FROM mail_template WHERE mailbox_id = $1 AND id = $2", mailbox_id, id).await
    }

    pub async fn set_timers(&self, timers: &[MailTimer]) -> Result<()> {
        self.write(timers.to_vec(), |session, timers| Box::pin(stored::upsert_all(session, timers))).await
    }

    pub async fn timers(&self, mailbox_id: Uuid) -> Result<Vec<MailTimer>> {
        self.all_of("WHERE mailbox_id = $1 ORDER BY due_at, message_id", values![mailbox_id].into()).await
    }

    pub async fn due_timers(&self, now: OffsetDateTime) -> Result<Vec<MailTimer>> {
        self.all_of("WHERE due_at <= $1 ORDER BY due_at, message_id LIMIT $2", values![now, MAX_DUE].into()).await
    }

    pub async fn delete_timers(&self, mailbox_id: Uuid, message_ids: &[Uuid], kind: MailTimerKind) -> Result<u64> {
        if message_ids.is_empty() {
            return Ok(0);
        }

        self.write((mailbox_id, message_ids.to_vec(), kind), |session, (mailbox_id, message_ids, kind)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new("DELETE FROM mail_timer WHERE mailbox_id = ");
                sql.bind(*mailbox_id).and("kind = ", *kind).push(" AND message_id IN ").in_list(message_ids);
                session.execute(sql.sql(), sql.parameters()).await
            })
        })
        .await
    }

    pub async fn ensure_role_folder(
        &self,
        mailbox_id: Uuid,
        role: MailFolderRole,
        now: OffsetDateTime,
    ) -> Result<MailFolder> {
        self.write((mailbox_id, role, now), |session, (mailbox_id, role, now)| {
            Box::pin(async move {
                let mailbox = OpenMailbox::open(session, *mailbox_id).await?;
                let mut mailbox = mailbox.ok_or_else(|| StorageError::conflict("The mailbox has no mail yet."))?;
                if let Some(position) = mailbox.position_of(MailDestination::Role(*role)) {
                    return Ok(mailbox.folders[position].clone());
                }

                let is_taken = |name: &str| {
                    let key = name_key(name);
                    mailbox.folders.iter().any(|folder| name_key(&folder.name) == key)
                };
                let standard = role.standard_name();
                let name = std::iter::once(standard.to_owned())
                    .chain((2..).map(|number| format!("{standard} {number}")))
                    .find(|name| !is_taken(name))
                    .unwrap_or_default();
                let folder = mailbox.add_folder(*role, name, *now).await?;
                mailbox.save(true).await?;
                Ok(folder)
            })
        })
        .await
    }

    async fn all_of<T: Stored>(&self, rest: &'static str, parameters: Vec<Value<'static>>) -> Result<Vec<T>> {
        self.read(parameters, move |session, parameters| Box::pin(stored::select(session, rest, parameters))).await
    }

    async fn set<T: Stored>(&self, record: T) -> Result<()> {
        self.write(record, |session, record| Box::pin(stored::upsert(session, record))).await
    }

    async fn delete_one(&self, sql: &'static str, mailbox_id: Uuid, id: Uuid) -> Result<bool> {
        self.write((mailbox_id, id), move |session, (mailbox_id, id)| {
            Box::pin(async move { Ok(session.execute(sql, &values![*mailbox_id, *id]).await? > 0) })
        })
        .await
    }
}
