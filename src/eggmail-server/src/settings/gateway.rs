use std::ops::RangeInclusive;

use super::Settings;
use super::mail_clients::MailServers;
use super::problems::Problems;
use super::reader::SettingsReader;
use crate::domains::names;

const SERVERS: RangeInclusive<usize> = 1..=100;
const RECIPIENTS_A_DAY: RangeInclusive<i64> = 0..=1_000_000;
const HELD_MEGABYTES: RangeInclusive<i64> = 1..=1024 * 1024;
const OFFLINE_DAYS: RangeInclusive<i64> = 1..=30;
const HELD_DAYS: RangeInclusive<i64> = 1..=90;

#[derive(Debug, Clone)]
pub struct GatewaySettings {
    pub enabled: bool,
    pub shared_domain: Option<String>,
    pub max_servers_per_person: usize,
    pub daily_send_limit: i64,
    pub max_held_megabytes: i64,
    pub max_offline_days: i64,
    pub max_held_days: i64,
}

impl GatewaySettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        let shared_domain: Option<String> = reader.optional("Gateway:SharedDomain");
        Self {
            enabled: reader.value("Gateway:Enabled", false),
            shared_domain: shared_domain.map(|domain| names::normalize(&domain).unwrap_or(domain)),
            max_servers_per_person: reader.value("Gateway:MaxServersPerPerson", 5),
            daily_send_limit: reader.value("Gateway:DailySendLimit", 100),
            max_held_megabytes: reader.value("Gateway:MaxHeldMegabytes", 1024),
            max_offline_days: reader.value("Gateway:MaxOfflineDays", 3),
            max_held_days: reader.value("Gateway:MaxHeldDays", 30),
        }
    }

    pub(super) fn check(&self, settings: &Settings, problems: &mut Problems) {
        problems.add_unless(
            self.shared_domain.as_deref().is_none_or(|domain| names::normalize(domain).is_some()),
            "Gateway:SharedDomain must be a domain name, such as mail.example.com.",
        );
        problems.add_unless(
            SERVERS.contains(&self.max_servers_per_person),
            format!("Gateway:MaxServersPerPerson must be between {} and {}.", SERVERS.start(), SERVERS.end()),
        );
        let checks = [
            ("Gateway:DailySendLimit", self.daily_send_limit, RECIPIENTS_A_DAY),
            ("Gateway:MaxHeldMegabytes", self.max_held_megabytes, HELD_MEGABYTES),
            ("Gateway:MaxOfflineDays", self.max_offline_days, OFFLINE_DAYS),
            ("Gateway:MaxHeldDays", self.max_held_days, HELD_DAYS),
        ];
        for (key, value, allowed) in checks {
            let problem = format!("{key} must be between {} and {}.", allowed.start(), allowed.end());
            problems.add_unless(allowed.contains(&value), problem);
        }

        if !self.enabled {
            return;
        }

        problems.add_unless(
            settings.inbound.enabled,
            "Inbound:Enabled must be true when Gateway:Enabled is true: the gateway receives mail for other servers.",
        );
        problems.add_unless(
            settings.dashboard.public_url.is_some(),
            "Dashboard:PublicUrl is required when Gateway:Enabled is true: people approve their servers there.",
        );
        problems.add_unless(
            MailServers::of_settings(settings).is_some(),
            "MailClients:Hostname or Hostname must be a fully qualified host name when Gateway:Enabled is true: other \
             servers send their mail there.",
        );
    }
}
