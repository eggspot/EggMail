use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Row, values};
use crate::error::Result;
use crate::records::{AgentConnection, OAuthClient, OAuthCode};
use crate::stores::stored::{self, Stored as _};

impl ConfigStore {
    pub async fn agent_connections(&self, user_id: Uuid) -> Result<Vec<AgentConnection>> {
        let rest = "WHERE user_id = $1 AND revoked_at IS NULL ORDER BY created_at, id";
        self.all(rest, values![user_id].into()).await
    }

    pub async fn agent_connection(&self, id: Uuid) -> Result<Option<AgentConnection>> {
        self.one("WHERE id = $1", values![id].into()).await
    }

    pub async fn find_agent_connection_by_key(&self, key_hash: &[u8]) -> Result<Option<AgentConnection>> {
        self.one("WHERE key_hash = $1 AND revoked_at IS NULL", values![key_hash.to_vec()].into()).await
    }

    pub async fn upsert_agent_connection(&self, connection: &AgentConnection) -> Result<()> {
        self.upsert(connection.clone()).await
    }

    pub async fn rotate_refresh_token(
        &self,
        current_hash: &[u8],
        next_hash: &[u8],
        at: OffsetDateTime,
    ) -> Result<Option<AgentConnection>> {
        self.write(values![current_hash.to_vec(), next_hash.to_vec(), at], |session, parameters| {
            Box::pin(async move {
                let sql = format!(
                    "UPDATE agent_connection SET refresh_token_hash = $2, last_used_at = $3 \
                     WHERE refresh_token_hash = $1 AND revoked_at IS NULL RETURNING {}",
                    AgentConnection::COLUMNS.join(", ")
                );
                session.record(&sql, parameters, |row: &mut Row| AgentConnection::read(row)).await
            })
        })
        .await
    }

    pub async fn touch_agent_connection(&self, id: Uuid, at: OffsetDateTime) -> Result<()> {
        let sql = "UPDATE agent_connection SET last_used_at = $2 WHERE id = $1";
        self.change(sql, values![id, at].into()).await.map(drop)
    }

    pub async fn revoke_agent_connection(&self, user_id: Uuid, id: Uuid, at: OffsetDateTime) -> Result<bool> {
        self.write((user_id, id, at), |session, (user_id, id, at)| {
            Box::pin(async move {
                let revoke = "UPDATE agent_connection SET revoked_at = $3, key_hash = NULL, refresh_token_hash = NULL \
                    WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL";
                if session.execute(revoke, &values![*id, *user_id, *at]).await? == 0 {
                    return Ok(false);
                }

                for sql in [
                    "DELETE FROM user_access_token WHERE agent_connection_id = $1",
                    "DELETE FROM oauth_code WHERE agent_connection_id = $1",
                ] {
                    session.execute(sql, &values![*id]).await?;
                }

                Ok(true)
            })
        })
        .await
    }

    pub async fn oauth_client(&self, client_id: &str) -> Result<Option<OAuthClient>> {
        self.one("WHERE client_id = $1", values![client_id.to_owned()].into()).await
    }

    pub async fn upsert_oauth_client(&self, client: &OAuthClient) -> Result<()> {
        self.upsert(client.clone()).await
    }

    pub async fn delete_unused_oauth_clients(&self, created_before: OffsetDateTime) -> Result<u64> {
        let sql = "DELETE FROM oauth_client WHERE created_at < $1 \
            AND NOT EXISTS (SELECT 1 FROM agent_connection a WHERE a.client_id = oauth_client.client_id)";
        self.change(sql, values![created_before].into()).await
    }

    pub async fn add_oauth_code(&self, connection: &AgentConnection, code: &OAuthCode) -> Result<()> {
        self.write((connection.clone(), code.clone()), |session, (connection, code)| {
            Box::pin(async move {
                stored::upsert(session, connection).await?;
                stored::insert(session, code).await
            })
        })
        .await
    }

    pub async fn take_oauth_code(&self, code_hash: &[u8], now: OffsetDateTime) -> Result<Option<OAuthCode>> {
        let code = self
            .write(values![code_hash.to_vec()], |session, parameters| {
                Box::pin(async move {
                    let sql = format!(
                        "DELETE FROM oauth_code WHERE code_hash = $1 RETURNING {}",
                        OAuthCode::COLUMNS.join(", ")
                    );
                    session.record(&sql, parameters, |row: &mut Row| OAuthCode::read(row)).await
                })
            })
            .await?;
        Ok(code.filter(|code| code.expires_at > now))
    }

    pub async fn delete_expired_oauth_codes(&self, now: OffsetDateTime) -> Result<u64> {
        self.change("DELETE FROM oauth_code WHERE expires_at <= $1", values![now].into()).await
    }
}
