use std::net::IpAddr;
use std::time::Duration;

use eggmail_core::IpNetwork;

use super::Settings;
use super::problems::Problems;
use super::reader::SettingsReader;
use super::smtp::{EVERY_ADDRESS, MEBIBYTE};

const MEMORY_PER_MESSAGE: u64 = 2;

#[derive(Debug, Clone)]
pub struct ImapSettings {
    pub enabled: bool,
    pub port: u16,
    pub bind_address: IpAddr,
    pub max_connections: usize,
    pub max_connections_per_network: usize,
    pub max_memory: u64,
    pub max_memory_per_network: u64,
    pub inactivity_timeout: Duration,
    pub trusted_proxies: Vec<IpNetwork>,
}

impl ImapSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            enabled: reader.value("Imap:Enabled", true),
            port: reader.value("Imap:Port", 4993),
            bind_address: reader.value("Imap:BindAddress", EVERY_ADDRESS),
            max_connections: reader.value("Imap:MaxConnections", 5000),
            max_connections_per_network: reader.value("Imap:MaxConnectionsPerIp", 200),
            max_memory: reader.value("Imap:MaxInFlightBytes", 256 * MEBIBYTE),
            max_memory_per_network: reader.value("Imap:MaxInFlightBytesPerIp", 128 * MEBIBYTE),
            inactivity_timeout: reader.value("Imap:InactivityTimeout", Duration::from_mins(30)),
            trusted_proxies: reader.values("Imap:TrustedProxies"),
        }
    }

    pub(super) fn check(&self, settings: &Settings, problems: &mut Problems) {
        problems.add_unless(self.max_connections >= 1, "Imap:MaxConnections must be at least 1.");
        problems.add_unless(self.max_connections_per_network >= 1, "Imap:MaxConnectionsPerIp must be at least 1.");
        problems.add_unless(
            self.inactivity_timeout >= Duration::from_mins(30) && self.inactivity_timeout <= Duration::from_hours(24),
            "Imap:InactivityTimeout must be between 00:30:00 (the shortest the IMAP standard allows) and 1.00:00:00.",
        );
        let smallest_memory = settings.smtp.max_message_size.saturating_mul(MEMORY_PER_MESSAGE);
        for (key, memory) in
            [("Imap:MaxInFlightBytes", self.max_memory), ("Imap:MaxInFlightBytesPerIp", self.max_memory_per_network)]
        {
            problems.add_unless(
                memory >= smallest_memory,
                format!("{key} must be at least {smallest_memory}: twice Smtp:MaxMessageSize."),
            );
        }

        if !self.enabled || self.port == 0 {
            return;
        }

        if let Some((name, _)) = settings.smtp.enabled_listeners().find(|(_, listener)| listener.port == self.port) {
            problems.add(format!("Imap:Port and the listener '{name}' use the same port {}.", self.port));
        }

        problems.add_unless(
            !settings.dashboard.uses_port(self.port),
            format!("Imap:Port and the dashboard use the same port {}.", self.port),
        );
    }
}
