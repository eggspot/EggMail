use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv6Addr};

use eggmail_core::IpNetwork;
use eggmail_smtp_server::{ListenerMode, ListenerOptions, ListenerRole};

use super::problems::Problems;
use super::reader::SettingsReader;

pub(crate) const MEBIBYTE: u64 = 1024 * 1024;
const SMALLEST_MESSAGE_LIMIT: u64 = 1024;
pub(super) const EVERY_ADDRESS: IpAddr = IpAddr::V6(Ipv6Addr::UNSPECIFIED);

#[derive(Debug, Clone)]
pub struct SmtpSettings {
    pub max_message_size: u64,
    pub max_recipients: usize,
    pub max_connections: usize,
    pub max_connections_per_network: usize,
    pub max_memory: u64,
    pub offers_chunking: bool,
    pub offers_smtp_utf8: bool,
    pub trusted_proxies: Vec<IpNetwork>,
    pub listeners: BTreeMap<String, ListenerSettings>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListenerSettings {
    pub port: u16,
    pub bind_address: IpAddr,
    pub mode: ListenerMode,
    pub role: ListenerRole,
    pub requires_auth: bool,
    pub enabled: bool,
    pub allows_insecure_auth: bool,
}

impl Default for ListenerSettings {
    fn default() -> Self {
        Self {
            port: 0,
            bind_address: EVERY_ADDRESS,
            mode: ListenerMode::StartTls,
            role: ListenerRole::Submission,
            requires_auth: true,
            enabled: true,
            allows_insecure_auth: false,
        }
    }
}

impl ListenerSettings {
    fn submission(port: u16, mode: ListenerMode, enabled: bool) -> Self {
        Self { port, mode, enabled, ..Self::default() }
    }

    fn read(reader: &SettingsReader<'_>, name: &str, default: Self) -> Self {
        let key = |setting: &str| format!("Smtp:Listeners:{name}:{setting}");
        Self {
            port: reader.value(&key("Port"), default.port),
            bind_address: reader.value(&key("BindAddress"), default.bind_address),
            mode: reader.value(&key("Mode"), default.mode),
            role: reader.value(&key("Role"), default.role),
            requires_auth: reader.value(&key("AuthRequired"), default.requires_auth),
            enabled: reader.value(&key("Enabled"), default.enabled),
            allows_insecure_auth: reader.value(&key("AllowInsecureAuth"), default.allows_insecure_auth),
        }
    }

    pub fn to_options(self, name: &str) -> ListenerOptions {
        ListenerOptions {
            address: self.bind_address,
            requires_auth: self.requires_auth,
            allows_insecure_auth: self.allows_insecure_auth,
            ..ListenerOptions::new(name, self.port, self.mode, self.role)
        }
    }

    fn nobody_can_sign_in(&self) -> bool {
        self.mode == ListenerMode::Plain
            && self.role == ListenerRole::Submission
            && self.requires_auth
            && !self.allows_insecure_auth
    }
}

pub fn default_listeners() -> BTreeMap<String, ListenerSettings> {
    let bounce = ListenerSettings {
        port: 2526,
        role: ListenerRole::Bounce,
        requires_auth: false,
        ..ListenerSettings::default()
    };
    let listeners = [
        ("submission", ListenerSettings::submission(5587, ListenerMode::StartTls, true)),
        ("submissions", ListenerSettings::submission(4465, ListenerMode::Implicit, true)),
        ("alternate", ListenerSettings::submission(2525, ListenerMode::StartTls, true)),
        ("alternate-587", ListenerSettings::submission(2587, ListenerMode::StartTls, false)),
        ("alternate-465", ListenerSettings::submission(2465, ListenerMode::Implicit, false)),
        ("bounce", bounce),
    ];
    listeners.map(|(name, listener)| (name.to_owned(), listener)).into()
}

impl SmtpSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        let mut listeners = default_listeners();
        for name in reader.names_under("Smtp:Listeners") {
            listeners.entry(name.to_ascii_lowercase()).or_default();
        }

        for (name, listener) in &mut listeners {
            *listener = ListenerSettings::read(reader, name, *listener);
        }

        Self {
            max_message_size: reader.value("Smtp:MaxMessageSize", 25 * MEBIBYTE),
            max_recipients: reader.value("Smtp:MaxRecipients", 50),
            max_connections: reader.value("Smtp:MaxConnections", 2000),
            max_connections_per_network: reader.value("Smtp:MaxConnectionsPerIp", 100),
            max_memory: reader.value("Smtp:MaxInFlightBytes", 512 * MEBIBYTE),
            offers_chunking: reader.value("Smtp:Chunking", true),
            offers_smtp_utf8: reader.value("Smtp:SmtpUtf8", true),
            trusted_proxies: reader.values("Smtp:TrustedProxies"),
            listeners,
        }
    }

    pub fn enabled_listeners(&self) -> impl Iterator<Item = (&str, &ListenerSettings)> {
        self.listeners.iter().filter(|(_, listener)| listener.enabled).map(|(name, listener)| (name.as_str(), listener))
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        problems
            .add_unless((1..=1000).contains(&self.max_recipients), "Smtp:MaxRecipients must be between 1 and 1000.");
        problems
            .add_unless(self.max_message_size >= SMALLEST_MESSAGE_LIMIT, "Smtp:MaxMessageSize must be at least 1024.");
        problems.add_unless(self.max_connections >= 1, "Smtp:MaxConnections must be at least 1.");
        problems.add_unless(self.max_connections_per_network >= 1, "Smtp:MaxConnectionsPerIp must be at least 1.");
        problems.add_unless(self.max_memory >= 1, "Smtp:MaxInFlightBytes must be at least 1.");
        let mut names_by_port: BTreeMap<u16, &str> = BTreeMap::new();
        for (name, listener) in self.enabled_listeners() {
            if let Some(other) = names_by_port.insert(listener.port, name).filter(|_| listener.port != 0) {
                problems.add(format!("Listeners '{other}' and '{name}' use the same port {}.", listener.port));
            }

            problems.add_unless(
                !listener.nobody_can_sign_in(),
                format!(
                    "Listener '{name}' is plain text with AuthRequired and no AllowInsecureAuth, so nobody could ever \
                     authenticate."
                ),
            );
        }
    }
}
