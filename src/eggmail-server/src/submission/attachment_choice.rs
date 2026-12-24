use eggmail_storage::StorageError;
use eggmail_storage::records::Tenant;
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

use crate::tenant_cache::TenantCache;

pub const SETTING_KEY: &str = "Content:StoreAttachments";

pub struct AttachmentChoice {
    config: ConfigStore,
    settings: TenantCache<Option<bool>>,
    server_default: bool,
}

impl AttachmentChoice {
    pub(super) fn new(config: ConfigStore, settings: TenantCache<Option<bool>>, server_default: bool) -> Self {
        Self { config, settings, server_default }
    }

    pub async fn of(&self, tenant: &Tenant) -> Result<bool, StorageError> {
        let setting = self.settings.get_or_load(tenant.id, self.stored_setting(tenant.id)).await?;
        Ok(setting.unwrap_or(tenant.store_attachments || self.server_default))
    }

    async fn stored_setting(&self, tenant_id: Uuid) -> Result<Option<bool>, StorageError> {
        let settings = self.config.settings(Some(tenant_id)).await?;
        let stored = settings.iter().find(|setting| setting.key.eq_ignore_ascii_case(SETTING_KEY));
        Ok(stored.and_then(|setting| serde_json::from_str(&setting.value_json).ok()))
    }
}
