use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Session, values};
use crate::error::Result;
use crate::records::{DashboardSession, IdentityProvider, PendingSignIn, RecoveryCode, SecondFactor};
use crate::stores::stored;

const REFRESH_FLAG: &str = "UPDATE dashboard_user SET has_second_factor = \
    EXISTS (SELECT 1 FROM second_factor WHERE user_id = $1) WHERE id = $1";

impl ConfigStore {
    pub async fn sessions_of_user(&self, user_id: Uuid, now: OffsetDateTime) -> Result<Vec<DashboardSession>> {
        self.all("WHERE user_id = $1 AND expires_at > $2 ORDER BY created_at DESC", values![user_id, now].into()).await
    }

    pub async fn second_factors(&self, user_id: Uuid) -> Result<Vec<SecondFactor>> {
        self.all("WHERE user_id = $1 ORDER BY created_at, id", values![user_id].into()).await
    }

    pub async fn second_factor_by_credential(&self, credential: &[u8]) -> Result<Option<SecondFactor>> {
        self.one("WHERE credential = $1", values![credential.to_vec()].into()).await
    }

    pub async fn add_second_factor(&self, factor: &SecondFactor, codes: &[RecoveryCode]) -> Result<()> {
        self.write((factor.clone(), codes.to_vec()), |session, (factor, codes)| {
            Box::pin(async move {
                stored::insert(session, factor).await?;
                if !codes.is_empty() {
                    replace_codes(session, factor.user_id, codes).await?;
                }

                session.execute(REFRESH_FLAG, &values![factor.user_id]).await.map(drop)
            })
        })
        .await
    }

    pub async fn use_authenticator_step(&self, id: Uuid, step: i64, now: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE second_factor SET last_step = $2, last_used_at = $3 WHERE id = $1 AND last_step < $2";
        Ok(self.change(sql, values![id, step, now].into()).await? > 0)
    }

    pub async fn use_passkey(&self, id: Uuid, sign_count: i64, now: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE second_factor SET sign_count = $2, last_used_at = $3 \
            WHERE id = $1 AND (sign_count < $2 OR (sign_count = 0 AND $2 = 0))";
        Ok(self.change(sql, values![id, sign_count, now].into()).await? > 0)
    }

    pub async fn delete_second_factor(&self, user_id: Uuid, id: Uuid) -> Result<bool> {
        self.write((user_id, id), |session, (user_id, id)| {
            Box::pin(async move {
                let sql = "DELETE FROM second_factor WHERE id = $1 AND user_id = $2";
                let is_deleted = session.execute(sql, &values![*id, *user_id]).await? > 0;
                session.execute(REFRESH_FLAG, &values![*user_id]).await?;
                let unused = "DELETE FROM recovery_code WHERE user_id = $1 \
                    AND NOT EXISTS (SELECT 1 FROM second_factor WHERE user_id = $1)";
                session.execute(unused, &values![*user_id]).await?;
                Ok(is_deleted)
            })
        })
        .await
    }

    pub async fn delete_second_factors(&self, user_id: Uuid) -> Result<u64> {
        self.write(user_id, |session, user_id| {
            Box::pin(async move {
                let deleted =
                    session.execute("DELETE FROM second_factor WHERE user_id = $1", &values![*user_id]).await?;
                session.execute("DELETE FROM recovery_code WHERE user_id = $1", &values![*user_id]).await?;
                session.execute(REFRESH_FLAG, &values![*user_id]).await?;
                Ok(deleted)
            })
        })
        .await
    }

    pub async fn replace_recovery_codes(&self, user_id: Uuid, codes: &[RecoveryCode]) -> Result<()> {
        self.write((user_id, codes.to_vec()), |session, (user_id, codes)| {
            Box::pin(replace_codes(session, *user_id, codes))
        })
        .await
    }

    pub async fn recovery_codes_left(&self, user_id: Uuid) -> Result<usize> {
        let codes: Vec<RecoveryCode> = self.all("WHERE user_id = $1", values![user_id].into()).await?;
        Ok(codes.len())
    }

    pub async fn use_recovery_code(&self, user_id: Uuid, code_hash: &[u8]) -> Result<bool> {
        let sql = "DELETE FROM recovery_code WHERE code_hash = $1 AND user_id = $2";
        Ok(self.change(sql, values![code_hash.to_vec(), user_id].into()).await? > 0)
    }

    pub async fn add_pending_sign_in(&self, pending: &PendingSignIn, now: OffsetDateTime) -> Result<()> {
        self.write((pending.clone(), now), |session, (pending, now)| {
            Box::pin(async move {
                session.execute("DELETE FROM pending_sign_in WHERE expires_at <= $1", &values![*now]).await?;
                stored::insert(session, pending).await
            })
        })
        .await
    }

    pub async fn pending_sign_in(&self, token_hash: &[u8], now: OffsetDateTime) -> Result<Option<PendingSignIn>> {
        self.one("WHERE token_hash = $1 AND expires_at > $2", values![token_hash.to_vec(), now].into()).await
    }

    pub async fn finish_pending_sign_in(&self, token_hash: &[u8]) -> Result<bool> {
        let sql = "DELETE FROM pending_sign_in WHERE token_hash = $1";
        Ok(self.change(sql, values![token_hash.to_vec()].into()).await? > 0)
    }

    pub async fn identity_provider(&self, tenant_id: Uuid) -> Result<Option<IdentityProvider>> {
        self.one("WHERE tenant_id = $1", values![tenant_id].into()).await
    }

    pub async fn set_identity_provider(&self, provider: &IdentityProvider) -> Result<()> {
        self.upsert(provider.clone()).await
    }

    pub async fn delete_identity_provider(&self, tenant_id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM identity_provider WHERE tenant_id = $1";
        Ok(self.change(sql, values![tenant_id].into()).await? > 0)
    }
}

async fn replace_codes(session: &mut Session, user_id: Uuid, codes: &[RecoveryCode]) -> Result<()> {
    session.execute("DELETE FROM recovery_code WHERE user_id = $1", &values![user_id]).await?;
    stored::insert_all(session, codes).await
}
