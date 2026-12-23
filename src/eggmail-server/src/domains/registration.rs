use std::sync::Arc;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::secrets::SecretProtector;
use eggmail_policy::VerificationSchedule;
use eggmail_storage::records::{DkimKey, Domain, DomainStatus};
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

use super::dkim_keys;
use super::records::RecordOptions;
use crate::change_signal::ChangeSignal;
use crate::error::Result;

#[derive(Debug, Clone)]
pub struct RegisteredDomain {
    pub domain: Domain,
    pub key: DkimKey,
}

#[derive(Clone)]
pub struct DomainRegistrar {
    pub config: ConfigStore,
    pub secrets: Arc<dyn SecretProtector>,
    pub clock: Arc<dyn Clock>,
    pub options: Arc<RecordOptions>,
    pub schedule: VerificationSchedule,
    pub changes: Arc<ChangeSignal>,
}

impl DomainRegistrar {
    pub async fn register(&self, tenant_id: Uuid, name: &str) -> Result<RegisteredDomain> {
        let now = self.clock.now();
        let domain = Domain {
            id: ids::new_id_at(now),
            tenant_id,
            name: name.to_owned(),
            status: DomainStatus::Pending,
            return_path_host: self.options.return_path_host(name),
            return_path_verified: false,
            created_at: now,
            last_checked_at: None,
            next_check_at: Some(self.schedule.first_check_at(now)),
            consecutive_failures: 0,
            temporary_failure_since: None,
            sending_paused: false,
            last_error: None,
        };
        let selector = dkim_keys::next_selector(&[], now);
        let key = dkim_keys::create(domain.id, selector, Arc::clone(&self.secrets), now, true).await?;
        self.config.add_dkim_key(&key).await?;
        let saved = self.config.upsert_domain(&domain).await;
        if saved.is_err() {
            self.config.delete_domain(domain.id, false).await?;
        }

        self.changes.note();
        saved?;
        Ok(RegisteredDomain { domain, key })
    }
}
