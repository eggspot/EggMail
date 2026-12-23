use std::time::Duration;

use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Row, Session, values};
use crate::error::Result;
use crate::instants;
use crate::records::{MailImport, MailImportProgress, MailImportSource, MailImportState};
use crate::stores::stored::{self, Stored as _};

const WAITING: &str = "WHERE state IN ($1, $2) AND source <> $3 AND lease_until <= $4 ORDER BY id LIMIT 1";

impl ConfigStore {
    pub async fn mail_imports(&self, mailbox_id: Uuid) -> Result<Vec<MailImport>> {
        self.all("WHERE mailbox_id = $1 ORDER BY created_at DESC, id DESC", values![mailbox_id].into()).await
    }

    pub async fn mail_import(&self, mailbox_id: Uuid, id: Uuid) -> Result<Option<MailImport>> {
        self.one("WHERE id = $1 AND mailbox_id = $2", values![id, mailbox_id].into()).await
    }

    pub async fn add_mail_import(&self, import: &MailImport, close_after: Option<OffsetDateTime>) -> Result<()> {
        let not_before = close_after.unwrap_or(instants::EPOCH);
        self.write((import.clone(), not_before), |session, (import, not_before)| {
            Box::pin(async move {
                let mut sql = stored::insert_sql::<MailImport>().replacen(") VALUES (", ", lease_until) VALUES (", 1);
                sql.pop();
                sql.push_str(&format!(", ${})", MailImport::COLUMNS.len() + 1));
                let mut parameters = import.values();
                parameters.push((*not_before).into());
                session.execute(&sql, &parameters).await.map(drop)
            })
        })
        .await
    }

    pub async fn claim_mail_import(
        &self,
        owner: &str,
        lease: Duration,
        now: OffsetDateTime,
    ) -> Result<Option<MailImport>> {
        let parameters = values![MailImportState::Running, MailImportState::Pending, MailImportSource::File, now];
        if self.one::<MailImport>(WAITING, parameters.into()).await?.is_none() {
            return Ok(None);
        }

        self.write((owner.to_owned(), now + lease, now), |session, (owner, lease_until, now)| {
            Box::pin(claim_import(session, owner, *lease_until, *now))
        })
        .await
    }

    pub async fn save_mail_import_progress(
        &self,
        id: Uuid,
        owner: &str,
        progress: &MailImportProgress,
        lease_until: OffsetDateTime,
    ) -> Result<bool> {
        let sql = "UPDATE mail_import SET progress_json = $4, total_messages = $5, copied_messages = $6, \
            skipped_messages = $7, lease_until = $8 WHERE id = $1 AND lease_owner = $2 AND state = $3";
        let MailImportProgress { progress_json, total_messages, copied_messages, skipped_messages } = progress.clone();
        let parameters = values![
            id,
            owner.to_owned(),
            MailImportState::Running,
            progress_json,
            total_messages,
            copied_messages,
            skipped_messages,
            lease_until
        ];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn release_mail_import(&self, owner: &str, try_again_at: Option<OffsetDateTime>) -> Result<()> {
        let sql = "UPDATE mail_import SET state = $2, lease_owner = NULL, lease_until = $3 \
            WHERE lease_owner = $1 AND state = $4";
        let not_before = try_again_at.unwrap_or(instants::EPOCH);
        let parameters = values![owner.to_owned(), MailImportState::Pending, not_before, MailImportState::Running];
        self.change(sql, parameters.into()).await.map(drop)
    }

    pub async fn pause_mail_import(&self, id: Uuid, close_after: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE mail_import SET state = $2, lease_owner = NULL, lease_until = $3 \
            WHERE id = $1 AND state IN ($4, $5) AND source <> $6";
        let parameters = values![
            id,
            MailImportState::Paused,
            close_after,
            MailImportState::Pending,
            MailImportState::Running,
            MailImportSource::File
        ];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn resume_mail_import(&self, id: Uuid) -> Result<bool> {
        let sql = "UPDATE mail_import SET state = $2, lease_until = $3 WHERE id = $1 AND state = $4";
        let parameters = values![id, MailImportState::Pending, instants::EPOCH, MailImportState::Paused];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn save_mail_import_upload(
        &self,
        id: Uuid,
        previous_progress_json: &str,
        progress: &MailImportProgress,
        close_after: OffsetDateTime,
    ) -> Result<bool> {
        let sql = "UPDATE mail_import SET progress_json = $4, total_messages = $5, copied_messages = $6, \
            skipped_messages = $7, lease_until = $8 \
            WHERE id = $1 AND state = $2 AND progress_json = $3 AND source = $9";
        let MailImportProgress { progress_json, total_messages, copied_messages, skipped_messages } = progress.clone();
        let parameters = values![
            id,
            MailImportState::Running,
            previous_progress_json.to_owned(),
            progress_json,
            total_messages,
            copied_messages,
            skipped_messages,
            close_after,
            MailImportSource::File
        ];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn close_abandoned_mail_imports(&self, error: &str, now: OffsetDateTime) -> Result<u64> {
        let sql = "UPDATE mail_import SET state = $1, last_error = $2, finished_at = $3, \
            connection_protected = NULL, lease_owner = NULL, lease_until = $4 \
            WHERE (state = $5 OR (state = $6 AND source = $7)) AND lease_until > $4 AND lease_until <= $3";
        let parameters = values![
            MailImportState::Failed,
            error.to_owned(),
            now,
            instants::EPOCH,
            MailImportState::Paused,
            MailImportState::Running,
            MailImportSource::File
        ];
        self.change(sql, parameters.into()).await
    }

    pub async fn forget_finished_mail_imports(&self, mailbox_id: Uuid, kept: i64) -> Result<u64> {
        let sql = "DELETE FROM mail_import WHERE mailbox_id = $1 AND finished_at IS NOT NULL AND id NOT IN \
            (SELECT id FROM mail_import WHERE mailbox_id = $1 ORDER BY created_at DESC, id DESC LIMIT $2)";
        self.change(sql, values![mailbox_id, kept].into()).await
    }

    pub async fn finish_mail_import(
        &self,
        id: Uuid,
        state: MailImportState,
        error: Option<&str>,
        at: OffsetDateTime,
    ) -> Result<bool> {
        let sql = "UPDATE mail_import SET state = $2, last_error = $3, finished_at = $4, connection_protected = NULL, \
            lease_owner = NULL, lease_until = $5 WHERE id = $1 AND finished_at IS NULL";
        let parameters = values![id, state, error.map(str::to_owned), at, instants::EPOCH];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn restart_mail_import(
        &self,
        id: Uuid,
        connection_protected: Option<&[u8]>,
        progress_json: &str,
    ) -> Result<bool> {
        let sql = "UPDATE mail_import SET state = $2, last_error = NULL, finished_at = NULL, \
            connection_protected = $3, lease_owner = NULL, lease_until = $4, progress_json = $5 \
            WHERE id = $1 AND finished_at IS NOT NULL";
        let connection = connection_protected.map(<[u8]>::to_vec);
        let parameters =
            values![id, MailImportState::Pending, connection, instants::EPOCH, progress_json.to_owned()];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }
}

async fn claim_import(
    session: &mut Session,
    owner: &str,
    lease_until: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<Option<MailImport>> {
    let sql = format!(
        "UPDATE mail_import SET state = $1, lease_owner = $2, lease_until = $3 WHERE id = (SELECT id FROM mail_import \
         WHERE state IN ($1, $4) AND source <> $5 AND lease_until <= $6 ORDER BY created_at, id LIMIT 1{}) RETURNING {}",
        session.dialect().lock_free_rows(),
        MailImport::COLUMNS.join(", ")
    );
    let parameters = values![
        MailImportState::Running,
        owner,
        lease_until,
        MailImportState::Pending,
        MailImportSource::File,
        now
    ];
    session.record(&sql, &parameters, |row: &mut Row| MailImport::read(row)).await
}
