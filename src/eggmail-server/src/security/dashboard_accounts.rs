use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_storage::records::{DashboardRole, DashboardUser, DashboardUserChange, DashboardUserUpdate, EndedSessions};
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

use super::api_keys::random_text;
use super::passwords::{self, HashingPlace};
use crate::api::text::has_unsafe_character;
use crate::error::{Result, ServerError};

pub const SHORTEST_PASSWORD: usize = 10;
pub const LONGEST_PASSWORD: usize = 1024;
pub const LONGEST_USER_NAME: usize = 256;
const GENERATED_PASSWORD_BYTES: usize = 18;

pub struct NewAccount<'a> {
    pub user_name: &'a str,
    pub password: &'a str,
    pub role: DashboardRole,
    pub tenant_id: Option<Uuid>,
    pub external_id: Option<&'a str>,
    pub display_name: Option<&'a str>,
    pub scopes: Option<&'a str>,
    pub must_change_password: bool,
}

impl<'a> NewAccount<'a> {
    pub fn administrator(user_name: &'a str, password: &'a str) -> Self {
        Self {
            user_name,
            password,
            role: DashboardRole::Admin,
            tenant_id: None,
            external_id: None,
            display_name: None,
            scopes: None,
            must_change_password: false,
        }
    }

    pub fn problem(&self) -> Option<String> {
        user_name_problem(self.user_name).or_else(|| password_problem(self.password)).or_else(|| {
            let belongs_to_tenant = self.tenant_id.is_some();
            match self.role {
                DashboardRole::Admin if belongs_to_tenant => Some("An admin does not belong to a tenant.".to_owned()),
                DashboardRole::Tenant | DashboardRole::Member if !belongs_to_tenant => {
                    Some("A tenant user needs a tenant.".to_owned())
                }
                _ => None,
            }
        })
    }

    pub async fn create(&self, config: &ConfigStore, clock: &dyn Clock) -> Result<DashboardUser> {
        if let Some(problem) = self.problem() {
            return Err(ServerError::new(problem));
        }

        let hash = hash_of(self.password).await?;
        let now = clock.now();
        let user = DashboardUser {
            id: ids::new_id_at(now),
            user_name: self.user_name.trim().to_owned(),
            password_hash: if self.must_change_password { passwords::with_change_required(&hash) } else { hash },
            role: self.role,
            tenant_id: self.tenant_id,
            enabled: true,
            created_at: now,
            external_id: self.external_id.map(str::to_owned),
            display_name: self.display_name.map(str::to_owned),
            scopes: self.scopes.map(str::to_owned),
            has_second_factor: false,
        };
        config.upsert_dashboard_user(&user).await?;
        Ok(user)
    }
}

pub fn user_name_problem(user_name: &str) -> Option<String> {
    let name = user_name.trim();
    let is_usable = (1..=LONGEST_USER_NAME).contains(&name.chars().count()) && !has_unsafe_character(name);
    (!is_usable)
        .then(|| format!("A user name of 1 to {LONGEST_USER_NAME} characters without control characters is required."))
}

pub fn password_problem(password: &str) -> Option<String> {
    match password.chars().count() {
        0..SHORTEST_PASSWORD => Some(format!("The password must have at least {SHORTEST_PASSWORD} characters.")),
        SHORTEST_PASSWORD..=LONGEST_PASSWORD => None,
        _ => Some(format!("The password must have at most {LONGEST_PASSWORD} characters.")),
    }
}

pub fn generate_password() -> String {
    random_text::<GENERATED_PASSWORD_BYTES>()
}

pub async fn has_administrator(config: &ConfigStore) -> Result<bool> {
    Ok(config.dashboard_users().await?.iter().any(|user| user.role == DashboardRole::Admin))
}

pub async fn set_password(config: &ConfigStore, user_id: Uuid, password: &str) -> Result<DashboardUserUpdate> {
    if let Some(problem) = password_problem(password) {
        return Err(ServerError::new(problem));
    }

    let change =
        DashboardUserChange { password_hash: Some(hash_of(password).await?), ..DashboardUserChange::default() };
    Ok(config.update_dashboard_user(user_id, &change, &EndedSessions::All).await?)
}

pub async fn hash_of(password: &str) -> Result<String> {
    let hash = HashingPlace::take().await.hash(password.to_owned()).await;
    hash.ok_or_else(|| ServerError::new("The password could not be hashed."))
}
