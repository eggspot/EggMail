use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::values;
use crate::error::Result;
use crate::records::{AdminApiKey, AppPassword, UserAccessToken};

impl ConfigStore {
    pub async fn admin_api_keys(&self) -> Result<Vec<AdminApiKey>> {
        self.all("ORDER BY created_at, id", Vec::new()).await
    }

    pub async fn find_admin_api_key(&self, key_hash: &[u8]) -> Result<Option<AdminApiKey>> {
        self.one("WHERE key_hash = $1", values![key_hash.to_vec()].into()).await
    }

    pub async fn add_admin_api_key(&self, key: &AdminApiKey) -> Result<()> {
        self.insert(key.clone()).await
    }

    pub async fn revoke_admin_api_key(&self, id: Uuid, at: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE admin_api_key SET revoked_at = $2 WHERE id = $1 AND revoked_at IS NULL";
        Ok(self.change(sql, values![id, at].into()).await? > 0)
    }

    pub async fn touch_admin_api_key(&self, id: Uuid, at: OffsetDateTime) -> Result<()> {
        self.change("UPDATE admin_api_key SET last_used_at = $2 WHERE id = $1", values![id, at].into()).await.map(drop)
    }

    pub async fn add_access_token(&self, token: &UserAccessToken) -> Result<()> {
        self.insert(token.clone()).await
    }

    pub async fn find_access_token(&self, token_hash: &[u8]) -> Result<Option<UserAccessToken>> {
        self.one("WHERE token_hash = $1", values![token_hash.to_vec()].into()).await
    }

    pub async fn delete_access_token(&self, token_hash: &[u8]) -> Result<bool> {
        let sql = "DELETE FROM user_access_token WHERE token_hash = $1";
        Ok(self.change(sql, values![token_hash.to_vec()].into()).await? > 0)
    }

    pub async fn delete_access_tokens_of_user(&self, user_id: Uuid) -> Result<u64> {
        self.change("DELETE FROM user_access_token WHERE user_id = $1", values![user_id].into()).await
    }

    pub async fn delete_expired_access_tokens(&self, now: OffsetDateTime) -> Result<u64> {
        self.change("DELETE FROM user_access_token WHERE expires_at <= $1", values![now].into()).await
    }

    pub async fn app_passwords(&self, user_id: Uuid) -> Result<Vec<AppPassword>> {
        self.all("WHERE user_id = $1 ORDER BY created_at, id", values![user_id].into()).await
    }

    pub async fn find_app_password(&self, password_hash: &[u8]) -> Result<Option<AppPassword>> {
        self.one("WHERE password_hash = $1", values![password_hash.to_vec()].into()).await
    }

    pub async fn add_app_password(&self, password: &AppPassword) -> Result<()> {
        self.insert(password.clone()).await
    }

    pub async fn touch_app_password(&self, id: Uuid, at: OffsetDateTime) -> Result<()> {
        self.change("UPDATE app_password SET last_used_at = $2 WHERE id = $1", values![id, at].into()).await.map(drop)
    }

    pub async fn delete_app_password(&self, user_id: Uuid, id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM app_password WHERE id = $1 AND user_id = $2";
        Ok(self.change(sql, values![id, user_id].into()).await? > 0)
    }
}
