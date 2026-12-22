use std::time::Duration;

use eggmail_storage::records::InboundCeilings;

use crate::settings::inbound::{BlocklistAction, InboundSettings};

const CONFIGURATION_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const MAX_CONFIGURATION_AGE: Duration = Duration::from_mins(5);
const USAGE_LIFETIME: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct InboundReceiveOptions {
    pub host_name: String,
    pub authentication_results_id: String,
    pub max_recipients: usize,
    pub max_transaction_bytes: u64,
    pub ceilings: InboundCeilings,
    pub server_retention_days: i64,
    pub max_verifications: usize,
    pub max_verifications_per_remote: usize,
    pub verification_timeout: Duration,
    pub checks_spf_for_internal_clients: bool,
    pub trusted_sealers: Vec<String>,
    pub blocklist_zones: Vec<String>,
    pub blocklist_action: BlocklistAction,
    pub blocklist_timeout: Duration,
    pub configuration_refresh_interval: Duration,
    pub max_configuration_age: Duration,
    pub usage_lifetime: Duration,
}

impl InboundReceiveOptions {
    pub fn of_settings(
        settings: &InboundSettings,
        host_name: &str,
        smtp_max_message_size: u64,
        server_retention_days: i64,
        max_retention_days: i64,
    ) -> Self {
        let own_id = settings.authentication_results_id.as_deref().map(str::trim).filter(|id| !id.is_empty());
        Self {
            host_name: host_name.to_owned(),
            authentication_results_id: own_id.unwrap_or(host_name).to_owned(),
            max_recipients: settings.max_recipients,
            max_transaction_bytes: settings.max_transaction_size,
            ceilings: ceilings_of(settings, smtp_max_message_size, max_retention_days),
            server_retention_days,
            max_verifications: settings.max_verifications,
            max_verifications_per_remote: settings.max_verifications_per_remote,
            verification_timeout: settings.verification_timeout,
            checks_spf_for_internal_clients: settings.checks_spf_for_internal_clients,
            trusted_sealers: settings.trusted_sealers.clone(),
            blocklist_zones: settings.blocklist_zones.clone(),
            blocklist_action: settings.blocklist_action,
            blocklist_timeout: settings.blocklist_timeout,
            configuration_refresh_interval: CONFIGURATION_REFRESH_INTERVAL,
            max_configuration_age: MAX_CONFIGURATION_AGE,
            usage_lifetime: USAGE_LIFETIME,
        }
    }

    pub fn own_ids(&self) -> Vec<&str> {
        let mut ids = vec![self.authentication_results_id.as_str()];
        if !self.host_name.eq_ignore_ascii_case(&self.authentication_results_id) {
            ids.push(&self.host_name);
        }

        ids
    }
}

pub fn ceilings_of(settings: &InboundSettings, smtp_max_message_size: u64, max_retention_days: i64) -> InboundCeilings {
    InboundCeilings {
        max_message_bytes: signed(settings.largest_message(smtp_max_message_size)),
        max_messages_per_minute: settings.max_messages_per_minute.into(),
        max_messages_per_minute_per_remote: settings.max_messages_per_minute_per_remote.into(),
        max_stored_bytes_per_domain: signed(settings.max_stored_bytes_per_domain),
        max_stored_bytes_per_tenant: signed(settings.max_stored_bytes_per_tenant),
        max_retention_days,
    }
}

fn signed(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}
