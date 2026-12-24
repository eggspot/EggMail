use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Part, Row, Value, values};
use crate::error::Result;
use crate::records::{Page, Suppression, SuppressionReason};
use crate::stores::stored;
use crate::{cursors, text};

const MAX_PAGE_SIZE: usize = 1000;

impl ConfigStore {
    pub async fn is_suppressed(&self, tenant_id: Uuid, address: &str) -> Result<bool> {
        if !text::is_storable(address) {
            return Ok(false);
        }

        let parameters: [Value<'static>; 2] = values![tenant_id, text::normalize_name(address)];
        self.shared
            .database
            .lookup(Part::Config, parameters, |session, parameters| {
                Box::pin(stored::exists(session, "suppression WHERE tenant_id = $1 AND address = $2", parameters))
            })
            .await
    }

    pub async fn suppression_reason(&self, tenant_id: Uuid, address: &str) -> Result<Option<SuppressionReason>> {
        if !text::is_storable(address) {
            return Ok(None);
        }

        let parameters: [Value<'static>; 2] = values![tenant_id, text::normalize_name(address)];
        self.shared
            .database
            .lookup(Part::Config, parameters, |session, parameters| {
                let sql = "SELECT reason FROM suppression WHERE tenant_id = $1 AND address = $2";
                Box::pin(session.record(sql, parameters, Row::kind))
            })
            .await
    }

    pub async fn add_suppression(&self, suppression: &Suppression) -> Result<()> {
        self.upsert(Suppression { address: text::normalize_name(&suppression.address), ..suppression.clone() }).await
    }

    pub async fn remove_suppression(&self, tenant_id: Uuid, address: &str) -> Result<bool> {
        if !text::is_storable(address) {
            return Ok(false);
        }

        let sql = "DELETE FROM suppression WHERE tenant_id = $1 AND address = $2";
        Ok(self.change(sql, values![tenant_id, text::normalize_name(address)].into()).await? > 0)
    }

    pub async fn suppressions(&self, tenant_id: Uuid, cursor: Option<&str>, limit: usize) -> Result<Page<Suppression>> {
        let limit = limit.clamp(1, MAX_PAGE_SIZE);
        let after = cursor.and_then(cursors::decode).filter(|address| text::is_storable(address)).unwrap_or_default();
        let rest = "WHERE tenant_id = $1 AND address > $2 ORDER BY address LIMIT $3";
        let rows = self.all(rest, values![tenant_id, after, limit + 1].into()).await?;
        Ok(Page::of_rows(rows, limit, |suppression: &Suppression| cursors::encode(&suppression.address)))
    }
}
