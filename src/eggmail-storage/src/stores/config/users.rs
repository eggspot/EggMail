use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Session, Value, values};
use crate::error::Result;
use crate::records::{
    DashboardRole, DashboardSession, DashboardUser, DashboardUserChange, DashboardUserRemoval, DashboardUserUpdate,
    EndedSessions, ExternalLogin,
};
use crate::stores::stored;
use crate::text;

const SESSIONS_OF_USER: &str = "DELETE FROM dashboard_session WHERE user_id = $1";
const EXTERNAL_LOGINS_OF_USER: &str = "DELETE FROM user_external_login WHERE user_id = $1";
const PENDING_SIGN_INS_OF_USER: &str = "DELETE FROM pending_sign_in WHERE user_id = $1";
const SIGN_IN_OF_USER: [&str; 5] = [
    EXTERNAL_LOGINS_OF_USER,
    PENDING_SIGN_INS_OF_USER,
    "DELETE FROM second_factor WHERE user_id = $1",
    "DELETE FROM recovery_code WHERE user_id = $1",
    "DELETE FROM user_preference WHERE user_id = $1",
];
const MAIL_ACCESS_OF_USER: [&str; 10] = [
    "DELETE FROM user_access_token WHERE user_id = $1",
    "DELETE FROM app_password WHERE user_id = $1",
    "DELETE FROM agent_connection WHERE user_id = $1",
    "DELETE FROM mailbox_member WHERE user_id = $1",
    "DELETE FROM gateway_address WHERE link_id IN (SELECT id FROM gateway_link WHERE user_id = $1)",
    "DELETE FROM gateway_link WHERE user_id = $1",
    "DELETE FROM push_subscription WHERE user_id = $1",
    "DELETE FROM collection_share WHERE user_id = $1 OR collection_id IN (SELECT id FROM collection WHERE user_id = $1)",
    "DELETE FROM collection_item WHERE collection_id IN (SELECT id FROM collection WHERE user_id = $1)",
    "DELETE FROM collection WHERE user_id = $1",
];

impl ConfigStore {
    pub async fn dashboard_users(&self) -> Result<Vec<DashboardUser>> {
        self.all("ORDER BY user_name", Vec::new()).await
    }

    pub async fn dashboard_users_of_tenant(&self, tenant_id: Uuid) -> Result<Vec<DashboardUser>> {
        self.all("WHERE tenant_id = $1 ORDER BY user_name", values![tenant_id].into()).await
    }

    pub async fn dashboard_user(&self, id: Uuid) -> Result<Option<DashboardUser>> {
        self.one("WHERE id = $1", values![id].into()).await
    }

    pub async fn find_dashboard_user(&self, user_name: &str) -> Result<Option<DashboardUser>> {
        if !text::is_storable(user_name) {
            return Ok(None);
        }

        self.one("WHERE user_name = $1", values![text::normalize_name(user_name)].into()).await
    }

    pub async fn dashboard_user_by_external_id(
        &self,
        tenant_id: Uuid,
        external_id: &str,
    ) -> Result<Option<DashboardUser>> {
        if !text::is_storable(external_id) {
            return Ok(None);
        }

        self.one("WHERE tenant_id = $1 AND external_id = $2", values![tenant_id, external_id.to_owned()].into()).await
    }

    pub async fn upsert_dashboard_user(&self, user: &DashboardUser) -> Result<()> {
        self.upsert(DashboardUser { user_name: text::normalize_name(&user.user_name), ..user.clone() }).await
    }

    pub async fn update_dashboard_user(
        &self,
        id: Uuid,
        change: &DashboardUserChange,
        ended: &EndedSessions,
    ) -> Result<DashboardUserUpdate> {
        self.write((id, change.clone(), ended.clone()), |session, (id, change, ended)| {
            Box::pin(update_user(session, *id, change, ended))
        })
        .await
    }

    pub async fn delete_dashboard_user(&self, id: Uuid, keeps_company_admin: bool) -> Result<DashboardUserRemoval> {
        self.write((id, keeps_company_admin), |session, (id, keeps_company_admin)| {
            Box::pin(delete_user(session, *id, *keeps_company_admin))
        })
        .await
    }

    pub async fn add_dashboard_session(&self, session: &DashboardSession) -> Result<()> {
        self.insert(session.clone()).await
    }

    pub async fn add_dashboard_session_of_verified_user(
        &self,
        session: &DashboardSession,
        verified: &DashboardUser,
    ) -> Result<bool> {
        self.write((session.clone(), verified.clone()), |session, (new, verified)| {
            Box::pin(async move {
                let current = user_by_id(session, verified.id).await?;
                let is_unchanged = current.is_some_and(|current| {
                    current.enabled
                        && current.password_hash == verified.password_hash
                        && current.role == verified.role
                        && current.tenant_id == verified.tenant_id
                });
                if is_unchanged {
                    stored::insert(session, new).await?;
                }

                Ok(is_unchanged)
            })
        })
        .await
    }

    pub async fn find_dashboard_session(&self, id_hash: &[u8]) -> Result<Option<DashboardSession>> {
        self.one("WHERE id_hash = $1", values![id_hash.to_vec()].into()).await
    }

    pub async fn touch_dashboard_session(&self, id_hash: &[u8], last_seen_at: OffsetDateTime) -> Result<()> {
        let sql = "UPDATE dashboard_session SET last_seen_at = $2 WHERE id_hash = $1";
        self.change(sql, values![id_hash.to_vec(), last_seen_at].into()).await.map(drop)
    }

    pub async fn delete_dashboard_session(&self, id_hash: &[u8]) -> Result<bool> {
        let sql = "DELETE FROM dashboard_session WHERE id_hash = $1";
        Ok(self.change(sql, values![id_hash.to_vec()].into()).await? > 0)
    }

    pub async fn delete_dashboard_sessions_of_user(&self, user_id: Uuid) -> Result<u64> {
        self.change("DELETE FROM dashboard_session WHERE user_id = $1", values![user_id].into()).await
    }

    pub async fn delete_expired_dashboard_sessions(&self, now: OffsetDateTime) -> Result<u64> {
        self.change("DELETE FROM dashboard_session WHERE expires_at <= $1", values![now].into()).await
    }

    pub async fn find_external_login(&self, provider: &str, subject: &str) -> Result<Option<ExternalLogin>> {
        if !text::is_storable(provider) || !text::is_storable(subject) {
            return Ok(None);
        }

        let parameters: [Value<'static>; 2] = values![provider.to_owned(), subject.to_owned()];
        self.one("WHERE provider = $1 AND subject = $2", parameters.into()).await
    }

    pub async fn external_logins(&self, user_id: Uuid) -> Result<Vec<ExternalLogin>> {
        self.all("WHERE user_id = $1 ORDER BY provider, subject", values![user_id].into()).await
    }

    pub async fn replace_external_login(&self, login: &ExternalLogin) -> Result<()> {
        self.write(login.clone(), |session, login| {
            Box::pin(async move {
                let others = "DELETE FROM user_external_login WHERE user_id = $1 AND provider = $2";
                session.execute(others, &values![login.user_id, &login.provider]).await?;
                stored::insert(session, login).await
            })
        })
        .await
    }

    pub async fn delete_external_login(&self, user_id: Uuid, provider: &str) -> Result<bool> {
        let sql = "DELETE FROM user_external_login WHERE user_id = $1 AND provider = $2";
        Ok(self.change(sql, values![user_id, provider.to_owned()].into()).await? > 0)
    }
}

async fn user_by_id(session: &mut Session, id: Uuid) -> Result<Option<DashboardUser>> {
    stored::select_one(session, "WHERE id = $1", &values![id]).await
}

async fn has_other_admin(session: &mut Session, id: Uuid) -> Result<bool> {
    let others = "dashboard_user WHERE id <> $1 AND role = $2 AND enabled = $3";
    stored::exists(session, others, &values![id, DashboardRole::Admin, true]).await
}

async fn has_other_company_admin(session: &mut Session, user: &DashboardUser) -> Result<bool> {
    let others = "dashboard_user WHERE id <> $1 AND role = $2 AND enabled = $3 AND tenant_id = $4 AND scopes IS NULL";
    stored::exists(session, others, &values![user.id, DashboardRole::Tenant, true, user.tenant_id]).await
}

async fn update_user(
    session: &mut Session,
    id: Uuid,
    change: &DashboardUserChange,
    ended: &EndedSessions,
) -> Result<DashboardUserUpdate> {
    let Some(current) = user_by_id(session, id).await? else {
        return Ok(DashboardUserUpdate::NotFound);
    };
    let Some(changed) = change.apply(&current) else {
        return Ok(DashboardUserUpdate::ChangedMeanwhile);
    };
    if current.is_active_admin() && !changed.is_active_admin() && !has_other_admin(session, id).await? {
        return Ok(DashboardUserUpdate::WouldRemoveLastAdmin);
    }

    let gives_up_company = current.is_active_company_admin() && !changed.is_active_company_admin();
    if change.keeps_company_admin && gives_up_company && !has_other_company_admin(session, &current).await? {
        return Ok(DashboardUserUpdate::WouldRemoveLastAdmin);
    }

    stored::upsert(session, &changed).await?;
    if changed.tenant_id != current.tenant_id {
        delete_data_of_user(session, id, &MAIL_ACCESS_OF_USER).await?;
        delete_data_of_user(session, id, &[EXTERNAL_LOGINS_OF_USER]).await?;
    }

    if !matches!(ended, EndedSessions::None) {
        delete_data_of_user(session, id, &[PENDING_SIGN_INS_OF_USER]).await?;
    }

    match ended {
        EndedSessions::None => {}
        EndedSessions::All => delete_data_of_user(session, id, &[SESSIONS_OF_USER]).await?,
        EndedSessions::AllExcept(kept) => {
            let others = "DELETE FROM dashboard_session WHERE user_id = $1 AND id_hash <> $2";
            session.execute(others, &values![id, kept]).await?;
        }
    }

    Ok(DashboardUserUpdate::Applied(changed))
}

async fn delete_data_of_user(session: &mut Session, id: Uuid, statements: &[&str]) -> Result<()> {
    for sql in statements {
        session.execute(sql, &values![id]).await?;
    }

    Ok(())
}

async fn delete_user(session: &mut Session, id: Uuid, keeps_company_admin: bool) -> Result<DashboardUserRemoval> {
    let Some(current) = user_by_id(session, id).await? else {
        return Ok(DashboardUserRemoval::NotFound);
    };
    if current.is_active_admin() && !has_other_admin(session, id).await? {
        return Ok(DashboardUserRemoval::WouldRemoveLastAdmin);
    }

    let is_company_admin = keeps_company_admin && current.is_active_company_admin();
    if is_company_admin && !has_other_company_admin(session, &current).await? {
        return Ok(DashboardUserRemoval::WouldRemoveLastAdmin);
    }

    delete_data_of_user(session, id, &[SESSIONS_OF_USER]).await?;
    delete_data_of_user(session, id, &SIGN_IN_OF_USER).await?;
    delete_data_of_user(session, id, &MAIL_ACCESS_OF_USER).await?;
    session.execute("DELETE FROM dashboard_user WHERE id = $1", &values![id]).await?;
    Ok(DashboardUserRemoval::Removed)
}
