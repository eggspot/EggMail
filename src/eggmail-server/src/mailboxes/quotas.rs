use std::collections::BTreeMap;
use std::sync::Arc;

use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::Storage;
use eggmail_storage::records::{Mailbox, Tenant};
use eggmail_webhooks::events;
use uuid::Uuid;

use crate::error::Result;
use crate::platform_events::PlatformEvents;

const LOG_SOURCE: &str = "mailboxes";
const PERCENT_WORTH_A_WARNING: i64 = 90;

#[derive(Debug, Clone, Copy)]
struct Fill {
    used_bytes: i64,
    quota_bytes: i64,
}

impl Fill {
    fn room(self) -> i64 {
        self.quota_bytes.saturating_sub(self.used_bytes).max(0)
    }

    fn became_nearly_full_with(self, added_bytes: i64) -> bool {
        let threshold = self.quota_bytes.saturating_mul(PERCENT_WORTH_A_WARNING);
        let is_nearly_full = |bytes: i64| bytes.saturating_mul(100) >= threshold;
        is_nearly_full(self.used_bytes) && !is_nearly_full(self.used_bytes - added_bytes)
    }
}

#[derive(Clone)]
pub struct MailboxQuotas {
    storage: Arc<Storage>,
    platform: PlatformEvents,
    log: Arc<dyn MtaLog>,
    default_bytes: i64,
}

impl MailboxQuotas {
    pub fn new(storage: Arc<Storage>, platform: PlatformEvents, log: Arc<dyn MtaLog>, default_bytes: i64) -> Self {
        Self { storage, platform, log, default_bytes }
    }

    pub fn of(&self, mailbox: &Mailbox) -> i64 {
        mailbox.quota_bytes.unwrap_or(self.default_bytes)
    }

    pub async fn limit_of(&self, mailbox: &Mailbox) -> Result<i64> {
        let quota_bytes = self.of(mailbox);
        let Some(tenant) = self.fill_of_tenant(mailbox.tenant_id).await? else {
            return Ok(quota_bytes);
        };
        Ok(quota_bytes.min(self.used_by(mailbox).await?.saturating_add(tenant.room())))
    }

    pub async fn has_room_for(&self, mailbox: &Mailbox, bytes: u64) -> Result<bool> {
        let (used, limit) = (self.used_by(mailbox).await?, self.limit_of(mailbox).await?);
        let needed = i64::try_from(bytes).unwrap_or(i64::MAX);
        Ok(used < limit && used.saturating_add(needed) <= limit)
    }

    pub async fn note_growth(&self, growth: &[(&Mailbox, i64)]) {
        if !self.platform.is_enabled() {
            return;
        }

        if let Err(error) = self.warn_when_nearly_full(growth).await {
            let message = "the platform could not be told how full a mailbox is";
            self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }

    async fn warn_when_nearly_full(&self, growth: &[(&Mailbox, i64)]) -> Result<()> {
        let mut growth_of_tenants = BTreeMap::<Uuid, i64>::new();
        for (mailbox, added_bytes) in growth.iter().copied() {
            *growth_of_tenants.entry(mailbox.tenant_id).or_default() += added_bytes;
            let fill = Fill { used_bytes: self.used_by(mailbox).await?, quota_bytes: self.of(mailbox) };
            if fill.became_nearly_full_with(added_bytes) {
                let Fill { used_bytes, quota_bytes } = fill;
                let draft = |tenant: &Tenant, at| {
                    events::mailbox_quota_warning(tenant, mailbox, used_bytes, quota_bytes, at)
                };
                self.platform.raise(mailbox.tenant_id, draft).await;
            }
        }

        for (tenant_id, added_bytes) in growth_of_tenants {
            let fill = self.fill_of_tenant(tenant_id).await?;
            let nearly_full = fill.filter(|fill| fill.became_nearly_full_with(added_bytes));
            if let Some(Fill { used_bytes, quota_bytes }) = nearly_full {
                let draft = |tenant: &Tenant, at| events::tenant_quota_warning(tenant, used_bytes, quota_bytes, at);
                self.platform.raise(tenant_id, draft).await;
            }
        }

        Ok(())
    }

    async fn fill_of_tenant(&self, tenant_id: Uuid) -> Result<Option<Fill>> {
        let tenant = self.storage.config.tenant(tenant_id).await?;
        let Some(quota_bytes) = tenant.and_then(|tenant| tenant.quota_bytes) else {
            return Ok(None);
        };
        let usage = self.storage.mail.usage_of_tenants(&[tenant_id]).await?;
        let used_bytes = usage.first().map_or(0, |usage| usage.used_bytes);
        Ok(Some(Fill { used_bytes, quota_bytes }))
    }

    async fn used_by(&self, mailbox: &Mailbox) -> Result<i64> {
        let usage = self.storage.mail.usage(&[mailbox.id]).await?;
        Ok(usage.first().map_or(0, |usage| usage.used_bytes))
    }
}
