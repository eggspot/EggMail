use std::time::Duration;

use super::Settings;
use super::problems::Problems;
use super::reader::SettingsReader;
use super::smtp::MEBIBYTE;
use super::tls::web_url;
use super::values::named_values;
use crate::domains::names;

pub const MAX_BLOCKLIST_ZONES: usize = 8;
const GIBIBYTE: u64 = 1024 * MEBIBYTE;
const SMALLEST_MESSAGE_LIMIT: u64 = 1024;
const MEMORY_PER_MESSAGE_IN_TENTHS: u64 = 42;
const DERIVED_MEMORY_PER_NETWORK_IN_TENTHS: u64 = 45;
const SMALLEST_MEMORY_PER_NETWORK: u64 = 2 * MEBIBYTE;
const MAX_ACTION_RETRIES: usize = 32;

#[derive(Debug, Clone)]
pub struct InboundSettings {
    pub enabled: bool,
    pub max_message_size: Option<u64>,
    pub max_recipients: usize,
    pub max_transaction_size: u64,
    pub max_messages_per_minute: u32,
    pub max_messages_per_minute_per_remote: u32,
    pub max_stored_bytes_per_domain: u64,
    pub max_stored_bytes_per_tenant: u64,
    pub authentication_results_id: Option<String>,
    pub checks_spf_for_internal_clients: bool,
    pub max_connections: usize,
    pub max_memory: u64,
    pub max_memory_per_network: u64,
    pub max_session_duration: Duration,
    pub verification_timeout: Duration,
    pub max_verifications: usize,
    pub max_verifications_per_remote: usize,
    pub trusted_sealers: Vec<String>,
    pub blocklist_zones: Vec<String>,
    pub blocklist_action: BlocklistAction,
    pub blocklist_timeout: Duration,
    pub srs_max_age_days: u32,
    pub api_base_url: Option<String>,
    pub actions: InboundActionSettings,
    pub max_webhook_text_bytes: usize,
    pub max_webhook_raw_bytes: usize,
    pub forwarding: ForwardingSettings,
    pub sends_dmarc_reports: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlocklistAction {
    #[default]
    Flag,
    Reject,
}

named_values!(BlocklistAction { "Flag" => Self::Flag, "Reject" => Self::Reject });

#[derive(Debug, Clone)]
pub struct InboundActionSettings {
    pub max_running: usize,
    pub max_running_per_tenant: usize,
    pub poll_interval: Duration,
    pub lease: Duration,
    pub retry_delays: Vec<Duration>,
}

#[derive(Debug, Clone, Copy)]
pub struct ForwardingSettings {
    pub max_queued_messages_per_tenant: u64,
    pub max_queued_bytes_per_tenant: u64,
    pub max_queued_messages_per_domain: u64,
}

impl InboundSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            enabled: reader.value("Inbound:Enabled", false),
            max_message_size: reader.optional("Inbound:MaxMessageSize"),
            max_recipients: reader.value("Inbound:MaxRecipients", 20),
            max_transaction_size: reader.value("Inbound:MaxTransactionBytes", 256 * MEBIBYTE),
            max_messages_per_minute: reader.value("Inbound:MaxMessagesPerMinute", 600),
            max_messages_per_minute_per_remote: reader.value("Inbound:MaxMessagesPerMinutePerRemote", 60),
            max_stored_bytes_per_domain: reader.value("Inbound:MaxStoredBytesPerDomain", 2 * GIBIBYTE),
            max_stored_bytes_per_tenant: reader.value("Inbound:MaxStoredBytesPerTenant", 10 * GIBIBYTE),
            authentication_results_id: reader.optional("Inbound:AuthenticationResultsId"),
            checks_spf_for_internal_clients: reader.value("Inbound:CheckSpfForInternalClients", false),
            max_connections: reader.value("Inbound:MaxConnections", 1000),
            max_memory: reader.value("Inbound:MaxInFlightBytes", 256 * MEBIBYTE),
            max_memory_per_network: reader.value("Inbound:MaxInFlightBytesPerRemote", 0),
            max_session_duration: reader.value("Inbound:MaxSessionDuration", Duration::from_mins(10)),
            verification_timeout: reader.value("Inbound:Verification:Timeout", Duration::from_secs(20)),
            max_verifications: reader.value("Inbound:Verification:MaxConcurrency", 32),
            max_verifications_per_remote: reader.value("Inbound:Verification:MaxConcurrencyPerRemote", 4),
            trusted_sealers: lower_case_names(reader.values("Inbound:Arc:TrustedSealers")),
            blocklist_zones: lower_case_names(reader.values("Inbound:Dnsbl:Zones")),
            blocklist_action: reader.value("Inbound:Dnsbl:Action", BlocklistAction::Flag),
            blocklist_timeout: reader.value("Inbound:Dnsbl:Timeout", Duration::from_secs(2)),
            srs_max_age_days: reader.value("Inbound:Srs:MaxAgeDays", 21),
            api_base_url: reader.optional("Inbound:ApiBaseUrl"),
            actions: InboundActionSettings {
                max_running: reader.value("Inbound:Action:Concurrency", 4),
                max_running_per_tenant: reader.value("Inbound:Action:MaxConcurrencyPerTenant", 2),
                poll_interval: reader.value("Inbound:Action:PollInterval", Duration::from_secs(1)),
                lease: reader.value("Inbound:Action:Lease", Duration::from_mins(2)),
                retry_delays: reader.values("Inbound:Action:RetrySchedule"),
            },
            max_webhook_text_bytes: reader.value("Inbound:Webhook:MaxTextBytes", 256 * 1024),
            max_webhook_raw_bytes: reader.value("Inbound:Webhook:MaxRawMessageBytes", 10 * 1024 * 1024),
            forwarding: ForwardingSettings {
                max_queued_messages_per_tenant: reader.value("Inbound:Forward:MaxQueuedMessagesPerTenant", 5000),
                max_queued_bytes_per_tenant: reader.value("Inbound:Forward:MaxQueuedBytesPerTenant", GIBIBYTE),
                max_queued_messages_per_domain: reader.value("Inbound:Forward:MaxQueuedMessagesPerDomain", 1000),
            },
            sends_dmarc_reports: reader.value("Inbound:SendDmarcReports", false),
        }
    }

    pub fn largest_message(&self, smtp_max_message_size: u64) -> u64 {
        self.max_message_size.unwrap_or(smtp_max_message_size)
    }

    pub fn connection_share(&self, smtp_max_connections: usize) -> usize {
        self.max_connections.min((smtp_max_connections / 2).max(1))
    }

    pub fn memory_share(&self, smtp_max_memory: u64) -> u64 {
        self.max_memory.min((smtp_max_memory / 2).max(1))
    }

    pub fn memory_per_network(&self, smtp_max_message_size: u64) -> u64 {
        if self.max_memory_per_network > 0 {
            return self.max_memory_per_network;
        }

        let largest = self.largest_message(smtp_max_message_size);
        in_tenths(largest, DERIVED_MEMORY_PER_NETWORK_IN_TENTHS).max(SMALLEST_MEMORY_PER_NETWORK)
    }

    pub(super) fn check(&self, settings: &Settings, problems: &mut Problems) {
        let largest = self.largest_message(settings.smtp.max_message_size);
        let limits = [
            (self.max_connections >= 1, "MaxConnections must be at least 1."),
            (self.max_memory >= 1, "MaxInFlightBytes must be at least 1."),
            (self.max_session_duration >= Duration::from_secs(1), "MaxSessionDuration must be at least one second."),
            (
                self.max_message_size.is_none_or(|size| size >= SMALLEST_MESSAGE_LIMIT),
                "MaxMessageSize must be at least 1024.",
            ),
            ((1..=1000).contains(&self.max_recipients), "MaxRecipients must be between 1 and 1000."),
            (self.max_transaction_size >= SMALLEST_MESSAGE_LIMIT, "MaxTransactionBytes must be at least 1024."),
            (
                largest <= self.max_transaction_size,
                "MaxTransactionBytes must be at least the largest inbound message (Inbound:MaxMessageSize, else \
                 Smtp:MaxMessageSize): otherwise a single message could never be accepted.",
            ),
            (self.max_messages_per_minute >= 1, "MaxMessagesPerMinute must be at least 1."),
            (self.max_messages_per_minute_per_remote >= 1, "MaxMessagesPerMinutePerRemote must be at least 1."),
            (
                is_within(self.verification_timeout, Duration::from_mins(5)),
                "Verification:Timeout must be between 1 millisecond and 5 minutes.",
            ),
            (self.max_verifications >= 1, "Verification:MaxConcurrency must be at least 1."),
            (self.max_verifications_per_remote >= 1, "Verification:MaxConcurrencyPerRemote must be at least 1."),
            ((1..=500).contains(&self.srs_max_age_days), "Srs:MaxAgeDays must be between 1 and 500."),
            (
                is_within(self.blocklist_timeout, Duration::from_secs(30)),
                "Dnsbl:Timeout must be between 1 millisecond and 30 seconds.",
            ),
            (
                self.api_base_url.as_deref().is_none_or(is_plain_base_url),
                "ApiBaseUrl must be an absolute http(s) URL without user information, query or fragment (for example \
                 https://mail.example.com).",
            ),
            (
                self.authentication_results_id.as_deref().is_none_or(is_plain_token),
                "AuthenticationResultsId must be a plain host or domain name.",
            ),
            (
                (1024..=8 * 1024 * 1024).contains(&self.max_webhook_text_bytes),
                "Webhook:MaxTextBytes must be between 1 KiB and 8 MiB.",
            ),
            (
                (1024..=256 * 1024 * 1024).contains(&self.max_webhook_raw_bytes),
                "Webhook:MaxRawMessageBytes must be between 1 KiB and 256 MiB.",
            ),
        ];
        for (is_fine, rule) in limits {
            problems.add_unless(is_fine, format!("Inbound:{rule}"));
        }

        self.actions.check(problems);
        problems.add_unless(
            self.actions.lease > settings.webhooks.sender.timeout,
            "Inbound:Action:Lease must be longer than Webhooks:Timeout.",
        );
        self.check_names(problems);
        if self.enabled {
            self.check_memory(settings, largest, problems);
        }
    }

    fn check_names(&self, problems: &mut Problems) {
        problems.add_unless(
            self.blocklist_zones.len() <= MAX_BLOCKLIST_ZONES,
            format!(
                "Inbound:Dnsbl:Zones lists {} zones; at most {MAX_BLOCKLIST_ZONES} (every one is a lookup per \
                 connection).",
                self.blocklist_zones.len()
            ),
        );
        for name in self.blocklist_zones.iter().chain(&self.trusted_sealers) {
            problems.add_unless(
                names::normalize(name).is_some(),
                format!(
                    "Inbound:Dnsbl:Zones and Inbound:Arc:TrustedSealers entries must be domain names; '{name}' is not."
                ),
            );
        }
    }

    fn check_memory(&self, settings: &Settings, largest: u64, problems: &mut Problems) {
        let total = settings.smtp.max_memory;
        if total < 2 {
            problems.add(
                "Smtp:MaxInFlightBytes must be at least 2 when Inbound:Enabled (the port-25 listener may use half of \
                 it).",
            );
            return;
        }

        let need = in_tenths(largest, MEMORY_PER_MESSAGE_IN_TENTHS);
        let usable = self.memory_share(total);
        problems.add_unless(
            usable >= need,
            format!(
                "Inbound:MaxInFlightBytes (at most half of Smtp:MaxInFlightBytes is used: {usable}) must be at least \
                 4.2 times the largest inbound message ({need} bytes for {largest}): raise it and \
                 Smtp:MaxInFlightBytes, or lower Inbound:MaxMessageSize."
            ),
        );
        problems.add_unless(
            self.max_memory_per_network == 0 || self.max_memory_per_network >= need,
            format!(
                "Inbound:MaxInFlightBytesPerRemote must be at least 4.2 times the largest inbound message ({need} \
                 bytes), or 0 to derive it."
            ),
        );
    }
}

impl InboundActionSettings {
    fn check(&self, problems: &mut Problems) {
        let is_count = |count: usize| (1..=256).contains(&count);
        let are_delays_fine =
            self.retry_delays.len() <= MAX_ACTION_RETRIES && self.retry_delays.iter().all(|delay| !delay.is_zero());
        problems.add_unless(
            is_count(self.max_running)
                && is_count(self.max_running_per_tenant)
                && !self.poll_interval.is_zero()
                && self.lease >= Duration::from_secs(10)
                && are_delays_fine,
            "Inbound:Action: Concurrency and MaxConcurrencyPerTenant must be between 1 and 256, PollInterval positive, \
             Lease at least 10 seconds, and RetrySchedule at most 32 positive delays.",
        );
    }
}

fn in_tenths(size: u64, tenths: u64) -> u64 {
    size.saturating_mul(tenths) / 10
}

fn is_within(duration: Duration, longest: Duration) -> bool {
    !duration.is_zero() && duration <= longest
}

fn lower_case_names(names: Vec<String>) -> Vec<String> {
    names.iter().map(|name| names::lower_case_name(name)).collect()
}

fn is_plain_base_url(text: &str) -> bool {
    web_url(text).is_some_and(|url| {
        url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none()
    })
}

fn is_plain_token(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_graphic() && !b";()\"\\".contains(&byte))
}
