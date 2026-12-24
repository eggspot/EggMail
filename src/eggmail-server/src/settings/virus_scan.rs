use std::time::Duration;

use super::problems::Problems;
use super::reader::SettingsReader;
use super::values::named_values;

const DEFAULT_PORT: u16 = 3310;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InfectedMailRule {
    #[default]
    Hold,
    Refuse,
}

named_values!(InfectedMailRule {
    "Hold" => Self::Hold,
    "Refuse" => Self::Refuse,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WhenUnavailable {
    #[default]
    TryLater,
    Deliver,
}

named_values!(WhenUnavailable {
    "TryLater" => Self::TryLater,
    "Deliver" => Self::Deliver,
});

#[derive(Debug, Clone)]
pub struct VirusScanSettings {
    pub address: Option<String>,
    pub timeout: Duration,
    pub infected_mail: InfectedMailRule,
    pub when_unavailable: WhenUnavailable,
}

impl VirusScanSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            address: reader.optional("VirusScan:ClamAv:Address"),
            timeout: reader.value("VirusScan:ClamAv:Timeout", Duration::from_secs(30)),
            infected_mail: reader.value("VirusScan:InfectedMail", InfectedMailRule::default()),
            when_unavailable: reader.value("VirusScan:WhenUnavailable", WhenUnavailable::default()),
        }
    }

    pub fn host_and_port(&self) -> Option<(String, u16)> {
        let address = self.address.as_deref()?.trim();
        let (host, port) = match address.rsplit_once(':') {
            Some((host, port)) if !host.ends_with(':') => (host, port.parse().ok()?),
            _ => (address, DEFAULT_PORT),
        };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        (!host.is_empty() && port > 0).then(|| (host.to_owned(), port))
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        problems.add_unless(
            self.address.is_none() || self.host_and_port().is_some(),
            "VirusScan:ClamAv:Address must be a host name with an optional port, such as clamav:3310.",
        );
        problems.add_unless(!self.timeout.is_zero(), "VirusScan:ClamAv:Timeout must be positive.");
    }
}
