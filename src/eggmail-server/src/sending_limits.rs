use std::sync::Arc;
use std::time::Duration;

use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_policy::{LimitSet, SendingLimits, SendingLimitsOptions};
use eggmail_storage::StorageError;
use eggmail_storage::records::Setting;
use eggmail_storage::stores::config::ConfigStore;
use tokio::time::sleep;

use crate::settings::delivery::SendingSettings;
use crate::settings::stored;

pub const PER_HOUR_KEY: &str = "Sending:PerHour";
pub const PER_DAY_KEY: &str = "Sending:PerDay";
const REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const LOG_SOURCE: &str = "sending";

pub fn options_of(settings: &SendingSettings) -> SendingLimitsOptions {
    SendingLimitsOptions {
        global: settings.global,
        tenant: settings.tenant,
        sending_domain: settings.sending_domain,
    }
}

pub struct SendingLimitRefresh {
    pub limits: Arc<SendingLimits>,
    pub config: ConfigStore,
    pub settings: SendingSettings,
    pub log: Arc<dyn MtaLog>,
}

impl SendingLimitRefresh {
    pub async fn run(&self) {
        loop {
            sleep(REFRESH_INTERVAL).await;
            self.run_once().await;
        }
    }

    pub async fn run_once(&self) {
        if let Err(error) = self.refresh().await {
            self.log.write(LogLevel::Warning, LOG_SOURCE, "could not refresh sending limits", Some(&error));
        }
    }

    pub async fn refresh(&self) -> Result<(), StorageError> {
        for tenant in self.config.tenants().await? {
            match own_limits(&self.config.settings(Some(tenant.id)).await?, self.settings.tenant) {
                Some(limits) => self.limits.set_tenant_limits(tenant.id, limits),
                None => self.limits.clear_tenant_limits(tenant.id),
            }
        }

        for domain in self.config.domains(None).await? {
            if self.settings.warm_up_enabled {
                self.limits.start_warm_up(&domain.name, domain.created_at.date());
            } else {
                self.limits.stop_warm_up(&domain.name);
            }
        }

        Ok(())
    }
}

fn own_limits(settings: &[Setting], defaults: LimitSet) -> Option<LimitSet> {
    let limit = |key: &str| -> Option<i64> {
        let setting = settings.iter().find(|setting| setting.key == key)?;
        stored::scalar(&setting.value_json)?.parse().ok().filter(|limit| *limit > 0)
    };
    let (per_hour, per_day) = (limit(PER_HOUR_KEY), limit(PER_DAY_KEY));
    (per_hour.is_some() || per_day.is_some())
        .then(|| LimitSet { per_hour: per_hour.or(defaults.per_hour), per_day: per_day.or(defaults.per_day) })
}
