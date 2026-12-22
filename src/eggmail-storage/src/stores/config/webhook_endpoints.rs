use std::sync::atomic::Ordering;

use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Session, values};
use crate::error::{ConflictReason, Result, StorageError};
use crate::records::{InboundActionKind, WebhookEndpoint};
use crate::stores::stored;

impl ConfigStore {
    pub fn webhook_endpoint_version(&self) -> u64 {
        self.shared.webhook_endpoint_version.load(Ordering::Acquire)
    }

    pub fn note_external_change(&self) {
        self.shared.webhook_endpoint_version.fetch_add(1, Ordering::AcqRel);
    }

    pub async fn webhook_endpoints(&self, tenant_id: Option<Uuid>) -> Result<Vec<WebhookEndpoint>> {
        match tenant_id {
            Some(tenant_id) => {
                self.all("WHERE tenant_id = $1 ORDER BY created_at, id", values![tenant_id].into()).await
            }
            None => self.all("ORDER BY created_at, id", Vec::new()).await,
        }
    }

    pub async fn webhook_endpoint(&self, id: Uuid) -> Result<Option<WebhookEndpoint>> {
        self.one("WHERE id = $1", values![id].into()).await
    }

    pub async fn upsert_webhook_endpoint(&self, endpoint: &WebhookEndpoint) -> Result<()> {
        self.upsert(endpoint.clone()).await?;
        self.note_external_change();
        Ok(())
    }

    pub async fn delete_webhook_endpoint(&self, tenant_id: Uuid, id: Uuid) -> Result<bool> {
        let was_deleted = self
            .write((tenant_id, id), |session, (tenant_id, id)| Box::pin(delete_endpoint(session, *tenant_id, *id)))
            .await?;
        self.note_external_change();
        Ok(was_deleted)
    }

    pub async fn note_webhook_endpoint_failure(
        &self,
        id: Uuid,
        at: OffsetDateTime,
    ) -> Result<Option<OffsetDateTime>> {
        self.write((id, at), |session, (id, at)| {
            Box::pin(async move {
                let start = "UPDATE webhook_endpoint SET failing_since = $2 \
                    WHERE id = $1 AND enabled = $3 AND failing_since IS NULL";
                session.execute(start, &values![*id, *at, true]).await?;
                let sql = "SELECT failing_since FROM webhook_endpoint WHERE id = $1 AND enabled = $2";
                let since = session.records(sql, &values![*id, true], |row| row.opt_time()).await?;
                Ok(since.into_iter().next().flatten())
            })
        })
        .await
    }

    pub async fn end_webhook_endpoint_failure(&self, id: Uuid) -> Result<()> {
        let sql = "UPDATE webhook_endpoint SET failing_since = NULL WHERE id = $1 AND failing_since IS NOT NULL";
        self.change(sql, values![id].into()).await.map(drop)
    }

    pub async fn disable_webhook_endpoint(&self, id: Uuid, reason: &str, at: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE webhook_endpoint SET enabled = $2, disabled_reason = $3, disabled_at = $4 \
            WHERE id = $1 AND enabled = $5";
        let changed = self.change(sql, values![id, false, reason.to_owned(), at, true].into()).await?;
        self.note_external_change();
        Ok(changed > 0)
    }
}

async fn delete_endpoint(session: &mut Session, tenant_id: Uuid, id: Uuid) -> Result<bool> {
    if !stored::exists(session, "webhook_endpoint WHERE id = $1 AND tenant_id = $2", &values![id, tenant_id]).await? {
        return Ok(false);
    }

    let in_routes = "inbound_route WHERE webhook_endpoint_id = $1 AND action_kind = $2";
    if stored::exists(session, in_routes, &values![id, InboundActionKind::Webhook]).await? {
        return Err(StorageError::conflict_because(
            ConflictReason::WebhookEndpointInUse,
            "The webhook endpoint is the target of inbound routes.",
        ));
    }

    session.execute("DELETE FROM webhook_endpoint WHERE id = $1", &values![id]).await?;
    Ok(true)
}
