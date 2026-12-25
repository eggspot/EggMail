#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::rand;
use eggmail_core::clock::Clock;
use eggmail_storage::StorageError;
use eggmail_storage::records::{
    AppPassword, DashboardRole, DashboardUser, Mailbox, MailboxPermission, MailboxStatus, Tenant,
};
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

use super::api_keys::digest_of;
use crate::company_policy::CompanyPolicy;
use crate::mailboxes::own_addresses::comparable;

const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
const LENGTH: usize = 20;
const GROUP_LENGTH: usize = 4;
const LONGEST_WRITTEN: usize = 64;
const BETWEEN_USES_NOTED: Duration = Duration::from_mins(5);

pub struct NewAppPassword {
    pub text: String,
    pub digest: Vec<u8>,
}

pub fn generate() -> NewAppPassword {
    let mut bytes = [0; LENGTH];
    rand::fill(&mut bytes).expect("the operating system provides random bytes");
    let characters = bytes.map(|byte| char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
    let groups: Vec<String> = characters.chunks(GROUP_LENGTH).map(|group| group.iter().collect()).collect();
    NewAppPassword { digest: digest_of(&characters.iter().collect::<String>()), text: groups.join("-") }
}

pub fn has_form(password: &str) -> bool {
    characters_of(password).is_some()
}

fn characters_of(password: &str) -> Option<String> {
    if password.len() > LONGEST_WRITTEN {
        return None;
    }

    let written = password.chars().filter(|character| !matches!(character, ' ' | '-'));
    let characters = written.map(|character| character.to_ascii_lowercase()).collect::<String>();
    let is_known = characters.bytes().all(|byte| ALPHABET.contains(&byte));
    (characters.len() == LENGTH && is_known).then_some(characters)
}

#[derive(Debug, Clone)]
pub struct MailAccount {
    pub user_id: Uuid,
    pub tenant: Tenant,
    pub mailbox: Mailbox,
    pub permission: MailboxPermission,
    password_digest: Vec<u8>,
}

#[derive(Clone)]
pub struct AppPasswords {
    config: ConfigStore,
    clock: Arc<dyn Clock>,
}

impl AppPasswords {
    pub fn new(config: ConfigStore, clock: Arc<dyn Clock>) -> Self {
        Self { config, clock }
    }

    pub async fn account_of(&self, user_name: &str, password: &str) -> Result<Option<MailAccount>, StorageError> {
        let Some(characters) = characters_of(password) else {
            return Ok(None);
        };
        let digest = digest_of(&characters);
        let Some(user) = self.owner_of(&digest).await? else {
            return Ok(None);
        };
        let mailbox = self.config.mailbox_by_address(&comparable(user_name)).await?;
        self.opened(user, mailbox, digest).await
    }

    pub async fn still_open(&self, account: &MailAccount) -> Result<Option<MailAccount>, StorageError> {
        let digest = account.password_digest.clone();
        let Some(user) = self.owner_of(&digest).await? else {
            return Ok(None);
        };
        let mailbox = self.config.mailbox(account.mailbox.id).await?;
        self.opened(user, mailbox, digest).await
    }

    async fn owner_of(&self, digest: &[u8]) -> Result<Option<DashboardUser>, StorageError> {
        let Some(password) = self.config.find_app_password(digest).await? else {
            return Ok(None);
        };
        self.note_use(&password).await;
        let user = self.config.dashboard_user(password.user_id).await?;
        Ok(user.filter(|user| user.enabled && user.role != DashboardRole::Admin))
    }

    async fn note_use(&self, password: &AppPassword) {
        let now = self.clock.now();
        if password.last_used_at.is_none_or(|last| now - last >= BETWEEN_USES_NOTED) {
            let _ = self.config.touch_app_password(password.id, now).await;
        }
    }

    async fn opened(
        &self,
        user: DashboardUser,
        mailbox: Option<Mailbox>,
        password_digest: Vec<u8>,
    ) -> Result<Option<MailAccount>, StorageError> {
        let is_there =
            |mailbox: &Mailbox| Some(mailbox.tenant_id) == user.tenant_id && mailbox.status != MailboxStatus::Deleted;
        let Some(mailbox) = mailbox.filter(is_there) else {
            return Ok(None);
        };
        let tenant = self
            .config
            .tenant(mailbox.tenant_id)
            .await?
            .filter(|tenant| tenant.enabled && CompanyPolicy::of(tenant).allows_app_passwords);
        let permission = self.config.mailbox_permission(mailbox.id, user.id).await?;
        let (Some(tenant), Some(permission)) = (tenant, permission) else {
            return Ok(None);
        };
        Ok(Some(MailAccount { user_id: user.id, tenant, mailbox, permission, password_digest }))
    }
}
