use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Session, values};
use crate::error::{Result, StorageError};
use crate::instants;
use crate::records::{DkimKey, Domain, DomainRemoval, MailboxStatus, VerpKey};
use crate::stores::stored;
use crate::text;

const DOMAIN_DATA: [&str; 13] = [
    "DELETE FROM dkim_key WHERE domain_id = $1",
    "DELETE FROM domain_record_check WHERE domain_id = $1",
    "DELETE FROM inbound_route WHERE domain_id = $1",
    "DELETE FROM inbound_domain_settings WHERE domain_id = $1",
    "DELETE FROM gateway_address WHERE domain_id = $1",
    "DELETE FROM gateway_link WHERE domain_id = $1",
    "DELETE FROM relay_route WHERE id IN (SELECT id FROM gateway_connection WHERE domain_id = $1)",
    "DELETE FROM gateway_connection WHERE domain_id = $1",
    "DELETE FROM mail_group_member WHERE group_id IN (SELECT id FROM mail_group WHERE domain_id = $1)",
    "DELETE FROM mail_group WHERE domain_id = $1",
    "DELETE FROM dmarc_report_row WHERE dmarc_report_id IN (SELECT id FROM dmarc_report WHERE domain_id = $1)",
    "DELETE FROM dmarc_report WHERE domain_id = $1",
    "DELETE FROM domain WHERE id = $1",
];

impl ConfigStore {
    pub async fn domains(&self, tenant_id: Option<Uuid>) -> Result<Vec<Domain>> {
        match tenant_id {
            Some(tenant_id) => self.all("WHERE tenant_id = $1 ORDER BY name", values![tenant_id].into()).await,
            None => self.all("ORDER BY name", Vec::new()).await,
        }
    }

    pub async fn domains_with_ids(&self, ids: &[Uuid]) -> Result<Vec<Domain>> {
        self.all_with_ids(ids).await
    }

    pub async fn domain(&self, id: Uuid) -> Result<Option<Domain>> {
        self.one("WHERE id = $1", values![id].into()).await
    }

    pub async fn find_domain(&self, name: &str) -> Result<Option<Domain>> {
        if !text::is_storable(name) {
            return Ok(None);
        }

        self.one("WHERE name = $1", values![text::normalize_domain(name)].into()).await
    }

    pub async fn upsert_domain(&self, domain: &Domain) -> Result<()> {
        self.upsert(Domain { name: text::normalize_domain(&domain.name), ..domain.clone() }).await
    }

    pub async fn domains_due_for_check(&self, now: OffsetDateTime, max: usize) -> Result<Vec<Domain>> {
        self.all("WHERE next_check_at <= $1 ORDER BY next_check_at, name LIMIT $2", values![now, max].into()).await
    }

    pub async fn delete_domain(&self, id: Uuid, purge_mailboxes: bool) -> Result<DomainRemoval> {
        self.write((id, purge_mailboxes), |session, (id, purge_mailboxes)| {
            Box::pin(delete_domain(session, *id, *purge_mailboxes))
        })
        .await
    }

    pub async fn dkim_keys(&self, domain_id: Uuid) -> Result<Vec<DkimKey>> {
        self.all("WHERE domain_id = $1 ORDER BY created_at, id", values![domain_id].into()).await
    }

    pub async fn add_dkim_key(&self, key: &DkimKey) -> Result<()> {
        self.insert(key.clone()).await
    }

    pub async fn set_active_dkim_key(&self, domain_id: Uuid, key_id: Uuid, at: OffsetDateTime) -> Result<()> {
        self.write((domain_id, key_id, at), |session, (domain_id, key_id, at)| {
            Box::pin(set_active_key(session, *domain_id, *key_id, *at))
        })
        .await
    }

    pub async fn delete_pending_dkim_key(&self, domain_id: Uuid, key_id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM dkim_key WHERE id = $1 AND domain_id = $2 AND active = $3 AND retired_at IS NULL";
        Ok(self.change(sql, values![key_id, domain_id, false].into()).await? > 0)
    }

    pub async fn verp_keys(&self) -> Result<Vec<VerpKey>> {
        self.all("ORDER BY key_id", Vec::new()).await
    }

    pub async fn add_verp_keys(&self, keys: &[VerpKey]) -> Result<()> {
        self.write(keys.to_vec(), |session, keys| Box::pin(stored::insert_all(session, keys))).await
    }

    pub async fn retire_verp_key(&self, key_id: u8, at: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE verp_key SET retired_at = $2 WHERE key_id = $1 AND retired_at IS NULL";
        Ok(self.change(sql, values![key_id, at].into()).await? > 0)
    }

    pub async fn delete_verp_key(&self, key_id: u8) -> Result<bool> {
        Ok(self.change("DELETE FROM verp_key WHERE key_id = $1", values![key_id].into()).await? > 0)
    }
}

async fn delete_domain(session: &mut Session, id: Uuid, purge_mailboxes: bool) -> Result<DomainRemoval> {
    let live_mailboxes = "mailbox WHERE domain_id = $1 AND status <> $2";
    if !purge_mailboxes && stored::exists(session, live_mailboxes, &values![id, MailboxStatus::Deleted]).await? {
        return Ok(DomainRemoval::HasMailboxes);
    }

    let purge_now = "UPDATE mailbox SET status = $2, deleted_at = $3 WHERE domain_id = $1";
    session.execute(purge_now, &values![id, MailboxStatus::Deleted, instants::EPOCH]).await?;
    session.execute("DELETE FROM mailbox_address WHERE domain_id = $1", &values![id]).await?;
    for sql in DOMAIN_DATA {
        session.execute(sql, &values![id]).await?;
    }

    Ok(DomainRemoval::Removed)
}

async fn set_active_key(session: &mut Session, domain_id: Uuid, key_id: Uuid, at: OffsetDateTime) -> Result<()> {
    if !stored::exists(session, "dkim_key WHERE id = $1 AND domain_id = $2", &values![key_id, domain_id]).await? {
        return Err(StorageError::invalid_input(format!("DKIM key {key_id} does not belong to domain {domain_id}.")));
    }

    let retire = "UPDATE dkim_key SET active = $3, retired_at = coalesce(retired_at, $4) \
        WHERE domain_id = $1 AND id <> $2 AND active = $5";
    session.execute(retire, &values![domain_id, key_id, false, at, true]).await?;
    session
        .execute("UPDATE dkim_key SET active = $2, retired_at = NULL WHERE id = $1", &values![key_id, true])
        .await
        .map(drop)
}
