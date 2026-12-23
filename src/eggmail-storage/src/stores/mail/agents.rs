use time::OffsetDateTime;
use uuid::Uuid;

use super::{MAX_PAGE_SIZE, MailStore};
use crate::engine::{Row, values};
use crate::error::Result;
use crate::records::{AgentActivity, MailApproval, MailApprovalState, MailUpload};
use crate::stores::stored::{self, stored};

stored!(MailUpload in "mail_upload" by ["mailbox_id", "id"] {
    mailbox_id: id,
    id: id,
    file_name: text,
    content_type: text,
    content: bytes,
    created_at: time,
    expires_at: time,
});

stored!(MailApproval in "mail_approval" by ["mailbox_id", "id"] {
    mailbox_id: id,
    id: id,
    draft_id: id,
    agent_connection_id: id,
    fingerprint: text,
    state: kind,
    requested_at: time,
    decided_by_user_id: opt_id,
    decided_at: opt_time,
});

stored!(AgentActivity in "agent_activity" by ["agent_connection_id", "id"] {
    agent_connection_id: id,
    id: id,
    mailbox_id: opt_id,
    at: time,
    action: text,
    detail: opt_text,
    refused: flag,
});

impl MailStore {
    pub async fn add_upload(&self, upload: MailUpload) -> Result<()> {
        self.write(upload, |session, upload| Box::pin(stored::insert(session, upload))).await
    }

    pub async fn upload(&self, mailbox_id: Uuid, id: Uuid, now: OffsetDateTime) -> Result<Option<MailUpload>> {
        self.read((mailbox_id, id, now), |session, (mailbox_id, id, now)| {
            Box::pin(async move {
                let rest = "WHERE mailbox_id = $1 AND id = $2 AND expires_at > $3";
                stored::select_one(session, rest, &values![*mailbox_id, *id, *now]).await
            })
        })
        .await
    }

    pub async fn upload_bytes(&self, mailbox_id: Uuid, now: OffsetDateTime) -> Result<i64> {
        self.read((mailbox_id, now), |session, (mailbox_id, now)| {
            Box::pin(async move {
                let sql = "SELECT COALESCE(SUM(LENGTH(content)), 0) FROM mail_upload \
                    WHERE mailbox_id = $1 AND expires_at > $2";
                Ok(session.record(sql, &values![*mailbox_id, *now], Row::int).await?.unwrap_or_default())
            })
        })
        .await
    }

    pub async fn delete_upload(&self, mailbox_id: Uuid, id: Uuid) -> Result<bool> {
        self.write((mailbox_id, id), |session, (mailbox_id, id)| {
            Box::pin(async move {
                let sql = "DELETE FROM mail_upload WHERE mailbox_id = $1 AND id = $2";
                Ok(session.execute(sql, &values![*mailbox_id, *id]).await? > 0)
            })
        })
        .await
    }

    pub async fn add_approval(&self, approval: MailApproval) -> Result<()> {
        self.write(approval, |session, approval| Box::pin(stored::insert(session, approval))).await
    }

    pub async fn waiting_approvals(&self, mailbox_id: Uuid) -> Result<Vec<MailApproval>> {
        self.read(mailbox_id, |session, mailbox_id| {
            Box::pin(async move {
                let rest = "WHERE mailbox_id = $1 AND state = $2 ORDER BY requested_at, id LIMIT $3";
                let parameters = values![*mailbox_id, MailApprovalState::Waiting, MAX_PAGE_SIZE];
                stored::select(session, rest, &parameters).await
            })
        })
        .await
    }

    pub async fn decide_approval(
        &self,
        mailbox_id: Uuid,
        id: Uuid,
        state: MailApprovalState,
        user_id: Uuid,
        now: OffsetDateTime,
    ) -> Result<Option<MailApproval>> {
        let input = (mailbox_id, id, state, user_id, now);
        self.write(input, |session, (mailbox_id, id, state, user_id, now)| {
            Box::pin(async move {
                let sql = "UPDATE mail_approval SET state = $3, decided_by_user_id = $4, decided_at = $5 \
                    WHERE mailbox_id = $1 AND id = $2 AND state = $6";
                let waiting = MailApprovalState::Waiting;
                let changed = values![*mailbox_id, *id, *state, *user_id, *now, waiting];
                if session.execute(sql, &changed).await? == 0 {
                    return Ok(None);
                }

                let rest = "WHERE mailbox_id = $1 AND id = $2";
                stored::select_one(session, rest, &values![*mailbox_id, *id]).await
            })
        })
        .await
    }

    pub async fn approval(&self, mailbox_id: Uuid, id: Uuid) -> Result<Option<MailApproval>> {
        self.read((mailbox_id, id), |session, (mailbox_id, id)| {
            Box::pin(async move {
                let rest = "WHERE mailbox_id = $1 AND id = $2";
                stored::select_one(session, rest, &values![*mailbox_id, *id]).await
            })
        })
        .await
    }

    pub async fn reopen_approval(&self, mailbox_id: Uuid, id: Uuid) -> Result<bool> {
        self.write((mailbox_id, id), |session, (mailbox_id, id)| {
            Box::pin(async move {
                let sql = "UPDATE mail_approval SET state = $3, decided_by_user_id = NULL, decided_at = NULL \
                    WHERE mailbox_id = $1 AND id = $2 AND state = $4 AND EXISTS (SELECT 1 FROM mail_message m \
                    WHERE m.mailbox_id = mail_approval.mailbox_id AND m.id = mail_approval.draft_id)";
                let states = (MailApprovalState::Waiting, MailApprovalState::Approved);
                Ok(session.execute(sql, &values![*mailbox_id, *id, states.0, states.1]).await? > 0)
            })
        })
        .await
    }

    pub async fn add_agent_activity(&self, activity: AgentActivity) -> Result<()> {
        self.write(activity, |session, activity| Box::pin(stored::insert(session, activity))).await
    }

    pub async fn agent_activity(&self, agent_connection_id: Uuid, limit: usize) -> Result<Vec<AgentActivity>> {
        self.read((agent_connection_id, limit.clamp(1, MAX_PAGE_SIZE)), |session, (agent_connection_id, limit)| {
            Box::pin(async move {
                let rest = "WHERE agent_connection_id = $1 ORDER BY id DESC LIMIT $2";
                stored::select(session, rest, &values![*agent_connection_id, *limit]).await
            })
        })
        .await
    }

    pub async fn count_agent_activity(
        &self,
        agent_connection_id: Uuid,
        action: &str,
        since: OffsetDateTime,
    ) -> Result<i64> {
        self.read((agent_connection_id, action.to_owned(), since), |session, (agent_connection_id, action, since)| {
            Box::pin(async move {
                let sql = "SELECT COUNT(*) FROM agent_activity WHERE agent_connection_id = $1 AND action = $2 \
                    AND NOT refused AND at >= $3";
                let count = session.record(sql, &values![*agent_connection_id, action, *since], Row::int).await?;
                Ok(count.unwrap_or(0))
            })
        })
        .await
    }
}
