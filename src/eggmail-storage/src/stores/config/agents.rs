use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Row, values};
use crate::error::Result;
use crate::instants;
use crate::records::{AgentConnection, EndedAgentConnections, OAuthClient, OAuthCode};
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

    pub async fn update_agent_permissions(&self, connection: &AgentConnection) -> Result<bool> {
        self.write(connection.clone(), |session, connection| {
            Box::pin(async move {
                let sql = "UPDATE agent_connection SET name = $3, mailbox_ids_json = $4, can_draft = $5, \
                    can_organize = $6, send_mode = $7, recipient_rule = $8, recipients_json = $9, \
                    daily_send_limit = $10 WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL";
                let changed = values![
                    connection.id,
                    connection.user_id,
                    &connection.name,
                    stored::to_json(&connection.mailbox_ids),
                    connection.can_draft,
                    connection.can_organize,
                    connection.send_mode,
                    connection.recipient_rule,
                    stored::to_json(&connection.recipients),
                    connection.daily_send_limit
                ];
                Ok(session.execute(sql, &changed).await? > 0)
            })
        })
        .await
    }

    pub async fn try_count_agent_send(&self, id: Uuid, now: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE agent_connection \
            SET send_count = CASE WHEN send_day = $2 THEN send_count + 1 ELSE 1 END, send_day = $2 \
            WHERE id = $1 AND revoked_at IS NULL \
            AND CASE WHEN send_day = $2 THEN send_count ELSE 0 END < daily_send_limit";
        Ok(self.change(sql, values![id, instants::day_number(now)].into()).await? > 0)
    }

    pub async fn take_back_agent_send(&self, id: Uuid, counted_at: OffsetDateTime) -> Result<()> {
        let sql = "UPDATE agent_connection SET send_count = send_count - 1 \
            WHERE id = $1 AND send_day = $2 AND send_count > 0";
        self.change(sql, values![id, instants::day_number(counted_at)].into()).await.map(drop)
    }

    pub async fn start_refresh_tokens(
        &self,
        id: Uuid,
        token_hash: &[u8],
        secret: &[u8],
        at: OffsetDateTime,
    ) -> Result<bool> {
        let sql = "UPDATE agent_connection SET refresh_token_hash = $2, refresh_secret = $3, \
            refresh_token_rotated_at = $4, last_used_at = $4 \
            WHERE id = $1 AND revoked_at IS NULL AND refresh_token_hash IS NULL";
        Ok(self.change(sql, values![id, token_hash.to_vec(), secret.to_vec(), at].into()).await? > 0)
    }

    pub async fn find_agent_connection_by_refresh_token(&self, token_hash: &[u8]) -> Result<Option<AgentConnection>> {
        let rest = "WHERE (refresh_token_hash = $1 OR previous_refresh_token_hash = $1) AND revoked_at IS NULL";
        self.one(rest, values![token_hash.to_vec()].into()).await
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
                    "UPDATE agent_connection SET refresh_token_hash = $2, previous_refresh_token_hash = $1, \
                     refresh_token_rotated_at = $3, last_used_at = $3 \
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
                let revoke = "UPDATE agent_connection SET revoked_at = $3, key_hash = NULL, refresh_token_hash = NULL, \
                    previous_refresh_token_hash = NULL, refresh_secret = NULL \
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

    pub async fn delete_ended_agent_connections(&self, ended: EndedAgentConnections) -> Result<u64> {
        let sql = "DELETE FROM agent_connection WHERE revoked_at < $1 \
            OR (key_hash IS NULL AND refresh_token_hash IS NULL AND revoked_at IS NULL AND created_at < $2) \
            OR refresh_token_rotated_at < $3";
        let EndedAgentConnections { revoked_before, unfinished_before, unused_before } = ended;
        self.change(sql, values![revoked_before, unfinished_before, unused_before].into()).await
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
