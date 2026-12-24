use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use eggmail_http_client::HeaderValue;
use eggmail_policy::sending_limits::LimitSet;
use eggmail_webhooks::{WebhookOptions, WebhookSenderOptions};

use super::problems::Problems;
use super::reader::SettingsReader;
use super::simple_variables::relay_problem;
use super::values::{SettingValue, named_values};

const MOST_IDLE_CONNECTIONS: usize = 256;

#[derive(Clone)]
pub struct DeliverySettings {
    pub workers: usize,
    pub max_tenant_share: usize,
    pub claim_batch_size: usize,
    pub claim_lease: Duration,
    pub poll_interval: Duration,
    pub helo_name: Option<String>,
    pub bounce_domain: Option<String>,
    pub max_recipients_per_transaction: usize,
    pub prefers_chunking: bool,
    pub max_idle_connections_per_target: usize,
    pub throttle: ThrottleSettings,
    pub relay: RelaySettings,
    pub retry_delays: Vec<Duration>,
    pub remote_port: u16,
    pub allows_private_mx_addresses: bool,
    pub public_sending_address: Option<IpAddr>,
}

#[derive(Debug, Clone)]
pub struct ThrottleSettings {
    pub max_connections: u32,
    pub max_messages_per_minute: f64,
    pub max_messages_per_connection: usize,
    pub initial_connections: u32,
    pub initial_messages_per_minute: f64,
}

impl DeliverySettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        let processors = std::thread::available_parallelism().map_or(1, usize::from);
        Self {
            workers: reader.value("Delivery:Workers", (processors * 8).max(32)),
            max_tenant_share: reader.value("Delivery:MaxTenantShare", 75),
            claim_batch_size: reader.value("Delivery:ClaimBatchSize", 100),
            claim_lease: reader.value("Delivery:ClaimLease", Duration::from_mins(15)),
            poll_interval: reader.value("Delivery:PollInterval", Duration::from_millis(250)),
            helo_name: reader.optional("Delivery:HeloName"),
            bounce_domain: reader.optional("Delivery:BounceDomain"),
            max_recipients_per_transaction: reader.value("Delivery:MaxRecipientsPerTransaction", 100),
            prefers_chunking: reader.value("Delivery:PreferChunking", false),
            max_idle_connections_per_target: reader.value("Delivery:MaxIdleConnectionsPerTarget", 2),
            throttle: ThrottleSettings {
                max_connections: reader.value("Delivery:Throttle:MaxConnections", 20),
                max_messages_per_minute: reader.value("Delivery:Throttle:MaxMessagesPerMinute", 600.0),
                max_messages_per_connection: reader.value("Delivery:Throttle:MaxMessagesPerConnection", 100),
                initial_connections: reader.value("Delivery:Throttle:InitialConnections", 5),
                initial_messages_per_minute: reader.value("Delivery:Throttle:InitialMessagesPerMinute", 120.0),
            },
            relay: RelaySettings::read(reader),
            retry_delays: reader.values("Delivery:RetryDelays"),
            remote_port: reader.value("Delivery:RemotePort", 25),
            allows_private_mx_addresses: reader.value("Delivery:AllowPrivateMxAddresses", false),
            public_sending_address: reader.optional("Delivery:PublicSendingIp"),
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        let positive = [
            ("Workers", self.workers >= 1),
            ("ClaimBatchSize", self.claim_batch_size >= 1),
            ("MaxRecipientsPerTransaction", self.max_recipients_per_transaction >= 1),
            ("Throttle:MaxMessagesPerConnection", self.throttle.max_messages_per_connection >= 1),
            ("Throttle:MaxConnections", self.throttle.max_connections >= 1),
            ("Throttle:InitialConnections", self.throttle.initial_connections >= 1),
            ("RemotePort", self.remote_port >= 1),
        ];
        for (name, is_positive) in positive {
            problems.add_unless(is_positive, format!("Delivery:{name} must be at least 1."));
        }

        problems.add_unless(
            (1..=100).contains(&self.max_tenant_share),
            "Delivery:MaxTenantShare must be between 1 and 100 (percent).",
        );
        let rates = [self.throttle.max_messages_per_minute, self.throttle.initial_messages_per_minute];
        problems.add_unless(
            rates.iter().all(|rate| *rate > 0.0),
            "Delivery:Throttle:MaxMessagesPerMinute and InitialMessagesPerMinute must be positive.",
        );
        let times = [self.claim_lease, self.poll_interval];
        problems.add_unless(
            times.iter().chain(&self.retry_delays).all(|time| !time.is_zero()),
            "Delivery:ClaimLease, Delivery:PollInterval and every entry of Delivery:RetryDelays must be positive.",
        );
        problems.add_unless(
            self.max_idle_connections_per_target <= MOST_IDLE_CONNECTIONS,
            "Delivery:MaxIdleConnectionsPerTarget must be between 0 and 256.",
        );
        self.relay.check(problems);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayTlsMode {
    None,
    StartTls,
    Required,
    Verify,
    Implicit,
}

named_values!(RelayTlsMode {
    "none" => Self::None,
    "starttls" => Self::StartTls,
    "required" => Self::Required,
    "verify" => Self::Verify,
    "implicit" => Self::Implicit,
});

impl RelayTlsMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::StartTls => "starttls",
            Self::Required => "required",
            Self::Verify => "verify",
            Self::Implicit => "implicit",
        }
    }
}

#[derive(Clone, Default)]
pub struct RelaySettings {
    pub address: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub password_file: Option<PathBuf>,
    pub tls_mode: Option<RelayTlsMode>,
}

impl RelaySettings {
    fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            address: reader.optional("Delivery:Relay:Address"),
            user: reader.optional("Delivery:Relay:User"),
            password: reader.optional("Delivery:Relay:Password"),
            password_file: reader.optional("Delivery:Relay:PasswordFile"),
            tls_mode: reader.optional("Delivery:Relay:TlsMode"),
        }
    }

    fn check(&self, problems: &mut Problems) {
        let has_password = self.password.is_some() || self.password_file.is_some();
        let Some(address) = &self.address else {
            problems.add_unless(
                self.user.is_none() && !has_password,
                "Delivery:Relay:User / Password / PasswordFile are set without Delivery:Relay:Address (host:port).",
            );
            return;
        };
        if let Some(problem) = relay_problem(address.trim()) {
            problems.add(format!("Delivery:Relay:Address: {problem}"));
        }

        problems.add_unless(
            self.password.is_none() || self.password_file.is_none(),
            "Delivery:Relay:Password and Delivery:Relay:PasswordFile are both set. Set only one.",
        );
        problems.add_unless(
            self.user.is_some() == has_password,
            "Delivery:Relay:User and a password (Delivery:Relay:Password or PasswordFile) go together: set both or \
             neither.",
        );
        problems.add_unless(
            self.user.is_none() || self.tls_mode != Some(RelayTlsMode::None),
            "Delivery:Relay:TlsMode none cannot be combined with a login: the password would travel in clear text.",
        );
    }
}

#[derive(Debug, Clone)]
pub struct SendingSettings {
    pub global: LimitSet,
    pub tenant: LimitSet,
    pub sending_domain: LimitSet,
    pub warm_up_enabled: bool,
}

impl SendingSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        let limit = |key: String| i64::try_from(reader.value::<u64>(&key, 0)).ok().filter(|limit| *limit > 0);
        let limits = |scope: &str| LimitSet {
            per_hour: limit(format!("Sending:{scope}PerHour")),
            per_day: limit(format!("Sending:{scope}PerDay")),
        };
        Self {
            global: limits("Global"),
            tenant: limits("Tenant"),
            sending_domain: limits("Domain"),
            warm_up_enabled: reader.value("Sending:WarmupEnabled", false),
        }
    }
}

impl SettingValue for HeaderValue {
    fn parse(text: &str) -> Option<Self> {
        Self::from_str(text.trim()).ok()
    }

    fn expected() -> String {
        "printable ASCII text (it is sent in a header)".to_owned()
    }
}

#[derive(Debug, Clone)]
pub struct WebhookSettings {
    pub allows_http: bool,
    pub sender: WebhookSenderOptions,
    pub dispatcher: WebhookOptions,
}

impl WebhookSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        let sender = WebhookSenderOptions::default();
        let default = WebhookOptions::default();
        let schedule: Vec<Duration> = reader.values("Webhooks:RetrySchedule");
        let max_snippet_bytes = reader.value("Webhooks:MaxResponseSnippetBytes", sender.max_snippet_bytes);
        let max_calls_per_endpoint = reader.value("Webhooks:MaxConcurrencyPerEndpoint", default.max_calls_per_endpoint);
        Self {
            allows_http: reader.value("Webhooks:AllowHttp", false),
            sender: WebhookSenderOptions {
                timeout: reader.value("Webhooks:Timeout", sender.timeout),
                max_snippet_bytes,
                user_agent: reader.value("Webhooks:UserAgent", sender.user_agent),
            },
            dispatcher: WebhookOptions {
                max_calls: reader.value("Webhooks:MaxConcurrency", default.max_calls),
                max_calls_per_endpoint,
                batch_size: reader.value("Webhooks:BatchSize", default.batch_size),
                poll_interval: reader.value("Webhooks:PollInterval", default.poll_interval),
                lease: reader.value("Webhooks:Lease", default.lease),
                disable_after: reader.value("Webhooks:DisableAfter", default.disable_after),
                retry_delays: if schedule.is_empty() { default.retry_delays } else { schedule },
                throttled_extra_delay: reader.value("Webhooks:ThrottleExtraDelay", default.throttled_extra_delay),
            },
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        let WebhookOptions { max_calls, max_calls_per_endpoint, batch_size, poll_interval, lease, .. } =
            &self.dispatcher;
        let positive = [
            ("Timeout", !self.sender.timeout.is_zero()),
            ("MaxConcurrency", *max_calls >= 1),
            ("MaxConcurrencyPerEndpoint", *max_calls_per_endpoint >= 1),
            ("BatchSize", *batch_size >= 1),
            ("PollInterval", !poll_interval.is_zero()),
            ("Lease", *lease > self.sender.timeout),
        ];
        for (name, is_positive) in positive {
            let rule = if name == "Lease" { "longer than Webhooks:Timeout" } else { "positive" };
            problems.add_unless(is_positive, format!("Webhooks:{name} must be {rule}."));
        }
    }
}
