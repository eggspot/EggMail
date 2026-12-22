use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::values;
use crate::error::Result;
use crate::records::GatewayLink;

impl ConfigStore {
    pub async fn gateway_links(&self) -> Result<Vec<GatewayLink>> {
        self.all("WHERE revoked_at IS NULL ORDER BY created_at, id", Vec::new()).await
    }

    pub async fn gateway_links_of_user(&self, user_id: Uuid) -> Result<Vec<GatewayLink>> {
        self.all("WHERE user_id = $1 AND revoked_at IS NULL ORDER BY created_at, id", values![user_id].into()).await
    }

    pub async fn gateway_link(&self, id: Uuid) -> Result<Option<GatewayLink>> {
        self.one("WHERE id = $1", values![id].into()).await
    }

    pub async fn find_gateway_link(&self, secret_hash: &[u8]) -> Result<Option<GatewayLink>> {
        self.one("WHERE secret_hash = $1 AND revoked_at IS NULL", values![secret_hash.to_vec()].into()).await
    }

    pub async fn upsert_gateway_link(&self, link: &GatewayLink) -> Result<()> {
        self.upsert(link.clone()).await
    }

    pub async fn mark_gateway_link_connected(&self, id: Uuid, at: OffsetDateTime) -> Result<()> {
        let sql = "UPDATE gateway_link SET last_connected_at = $2, offline_since = NULL WHERE id = $1";
        self.change(sql, values![id, at].into()).await.map(drop)
    }

    pub async fn mark_gateway_link_offline(&self, id: Uuid, at: OffsetDateTime) -> Result<()> {
        let sql = "UPDATE gateway_link SET offline_since = $2 WHERE id = $1 AND offline_since IS NULL";
        self.change(sql, values![id, at].into()).await.map(drop)
    }

    pub async fn revoke_gateway_link(&self, id: Uuid, at: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE gateway_link SET revoked_at = $2 WHERE id = $1 AND revoked_at IS NULL";
        Ok(self.change(sql, values![id, at].into()).await? > 0)
    }
}
