use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::values;
use crate::error::Result;
use crate::records::{ApiKey, SmtpCredential, Tenant};
use crate::text;

impl ConfigStore {
    pub async fn tenants(&self) -> Result<Vec<Tenant>> {
        self.all("ORDER BY name, id", Vec::new()).await
    }

    pub async fn tenants_after(&self, after: Uuid, limit: usize) -> Result<Vec<Tenant>> {
        self.all("WHERE id > $1 ORDER BY id LIMIT $2", values![after, limit].into()).await
    }

    pub async fn tenants_with_ids(&self, ids: &[Uuid]) -> Result<Vec<Tenant>> {
        self.all_with_ids(ids).await
    }

    pub async fn tenant(&self, id: Uuid) -> Result<Option<Tenant>> {
        self.one("WHERE id = $1", values![id].into()).await
    }

    pub async fn tenant_by_slug(&self, slug: &str) -> Result<Option<Tenant>> {
        if !text::is_storable(slug) {
            return Ok(None);
        }

        self.one("WHERE slug = $1", values![text::normalize_name(slug)].into()).await
    }

    pub async fn tenant_by_external_id(&self, external_id: &str) -> Result<Option<Tenant>> {
        if !text::is_storable(external_id) {
            return Ok(None);
        }

        self.one("WHERE external_id = $1", values![external_id.to_owned()].into()).await
    }

    pub async fn upsert_tenant(&self, tenant: &Tenant) -> Result<()> {
        self.upsert(Tenant { slug: text::normalize_name(&tenant.slug), ..tenant.clone() }).await
    }

    pub async fn set_tenant_policy(&self, id: Uuid, policy_json: &str) -> Result<bool> {
        let sql = "UPDATE tenant SET policy_json = $2 WHERE id = $1";
        Ok(self.change(sql, values![id, policy_json.to_owned()].into()).await? > 0)
    }

    pub async fn set_tenant_sending_address(&self, id: Uuid, sending_address_id: Option<Uuid>) -> Result<bool> {
        let sql = "UPDATE tenant SET sending_address_id = $2 WHERE id = $1";
        Ok(self.change(sql, values![id, sending_address_id].into()).await? > 0)
    }

    pub async fn tenants_with_a_sending_address(&self) -> Result<Vec<(Uuid, Uuid)>> {
        self.read((), |session, ()| {
            Box::pin(async move {
                let sql = "SELECT id, sending_address_id FROM tenant WHERE sending_address_id IS NOT NULL ORDER BY id";
                session.records(sql, &[], |row| Ok((row.id()?, row.id()?))).await
            })
        })
        .await
    }

    pub async fn find_api_key(&self, key_hash: &[u8]) -> Result<Option<ApiKey>> {
        self.one("WHERE key_hash = $1", values![key_hash.to_vec()].into()).await
    }

    pub async fn api_keys(&self, tenant_id: Uuid) -> Result<Vec<ApiKey>> {
        self.all("WHERE tenant_id = $1 ORDER BY created_at, id", values![tenant_id].into()).await
    }

    pub async fn add_api_key(&self, key: &ApiKey) -> Result<()> {
        self.insert(key.clone()).await
    }

    pub async fn revoke_api_key(&self, tenant_id: Uuid, key_id: Uuid, at: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE api_key SET revoked_at = $3 WHERE id = $1 AND tenant_id = $2 AND revoked_at IS NULL";
        Ok(self.change(sql, values![key_id, tenant_id, at].into()).await? > 0)
    }

    pub async fn touch_api_key(&self, key_id: Uuid, at: OffsetDateTime) -> Result<()> {
        self.change("UPDATE api_key SET last_used_at = $2 WHERE id = $1", values![key_id, at].into()).await.map(drop)
    }

    pub async fn find_smtp_credential(&self, user_name: &str) -> Result<Option<SmtpCredential>> {
        if !text::is_storable(user_name) {
            return Ok(None);
        }

        self.one("WHERE user_name = $1", values![user_name.to_owned()].into()).await
    }

    pub async fn smtp_credentials(&self, tenant_id: Uuid) -> Result<Vec<SmtpCredential>> {
        self.all("WHERE tenant_id = $1 ORDER BY user_name", values![tenant_id].into()).await
    }

    pub async fn upsert_smtp_credential(&self, credential: &SmtpCredential) -> Result<()> {
        self.upsert(credential.clone()).await
    }

    pub async fn delete_smtp_credential(&self, tenant_id: Uuid, credential_id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM smtp_credential WHERE id = $1 AND tenant_id = $2";
        Ok(self.change(sql, values![credential_id, tenant_id].into()).await? > 0)
    }
}
