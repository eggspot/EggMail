use std::time::Duration;

use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Row, Session, values};
use crate::error::Result;
use crate::instants;
use crate::records::{MailImport, MailImportProgress, MailImportState};
use crate::stores::stored::{self, Stored as _};

impl ConfigStore {
    pub async fn mail_imports(&self, mailbox_id: Uuid) -> Result<Vec<MailImport>> {
        self.all("WHERE mailbox_id = $1 ORDER BY created_at DESC, id DESC", values![mailbox_id].into()).await
    }

    pub async fn mail_import(&self, mailbox_id: Uuid, id: Uuid) -> Result<Option<MailImport>> {
        self.one("WHERE id = $1 AND mailbox_id = $2", values![id, mailbox_id].into()).await
    }

    pub async fn add_mail_import(&self, import: &MailImport) -> Result<()> {
        self.write(import.clone(), |session, import| {
            Box::pin(async move {
                let mut sql = stored::insert_sql::<MailImport>().replacen(") VALUES (", ", lease_until) VALUES (", 1);
                sql.pop();
                sql.push_str(&format!(", ${})", MailImport::COLUMNS.len() + 1));
                let mut parameters = import.values();
                parameters.push(instants::EPOCH.into());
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

    pub async fn release_mail_import(&self, id: Uuid, owner: &str) -> Result<()> {
        let sql = "UPDATE mail_import SET state = $3, lease_owner = NULL, lease_until = $4 \
            WHERE id = $1 AND lease_owner = $2 AND state = $5";
        let parameters =
            values![id, owner.to_owned(), MailImportState::Pending, instants::EPOCH, MailImportState::Running];
        self.change(sql, parameters.into()).await.map(drop)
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

    pub async fn restart_mail_import(&self, id: Uuid, connection_protected: Option<&[u8]>) -> Result<bool> {
        let sql = "UPDATE mail_import SET state = $2, last_error = NULL, finished_at = NULL, \
            connection_protected = $3, lease_owner = NULL, lease_until = $4 \
            WHERE id = $1 AND finished_at IS NOT NULL";
        let connection = connection_protected.map(<[u8]>::to_vec);
        Ok(self.change(sql, values![id, MailImportState::Pending, connection, instants::EPOCH].into()).await? > 0)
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
         WHERE state IN ($4, $1) AND lease_until <= $5 ORDER BY created_at, id LIMIT 1{}) RETURNING {}",
        session.dialect().lock_free_rows(),
        MailImport::COLUMNS.join(", ")
    );
    let parameters = values![MailImportState::Running, owner, lease_until, MailImportState::Pending, now];
    session.record(&sql, &parameters, |row: &mut Row| MailImport::read(row)).await
}
