use std::time::Duration;

use eggmail_core::IpNetwork;
use url::Url;

use super::dashboard::DashboardSettings;
use super::problems::Problems;
use super::reader::SettingsReader;
use super::smtp::MEBIBYTE;
use super::values::named_values;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CookieSecurity {
    #[default]
    Auto,
    Always,
    Never,
}

named_values!(CookieSecurity {
    "Auto" => Self::Auto,
    "Always" => Self::Always,
    "Never" => Self::Never,
});

#[derive(Debug, Clone)]
pub struct ApiSettings {
    pub max_body_size: usize,
    pub max_send_body_size: usize,
    pub max_send_memory: u64,
    pub max_attachments: usize,
    pub max_custom_headers: usize,
    pub max_tags: usize,
    pub session_lifetime: Duration,
    pub session_idle_timeout: Duration,
    pub remembered_session_lifetime: Duration,
    pub cookie_security: CookieSecurity,
    pub max_domains_per_tenant: usize,
    pub max_api_keys_per_tenant: usize,
    pub max_smtp_credentials_per_tenant: usize,
    pub max_webhooks_per_tenant: usize,
    pub max_inbound_routes_per_domain: usize,
    pub max_mailboxes_per_tenant: usize,
    pub max_statistics_rows: usize,
    pub metrics_networks: Vec<IpNetwork>,
    pub admin_key_networks: Vec<IpNetwork>,
    pub admin_key_port: Option<u16>,
    pub administrators_need_second_factor: bool,
    pub spf_include: Option<String>,
    pub embed_origins: Vec<String>,
}

const PRIVATE_NETWORKS: [&str; 7] =
    ["127.0.0.0/8", "::1/128", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7", "fe80::/10"];

impl ApiSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            max_body_size: reader.value("Api:MaxBodyBytes", 1024 * 1024),
            max_send_body_size: reader.value("Api:MaxSendBodyBytes", 40 * 1024 * 1024),
            max_send_memory: reader.value("Api:MaxInFlightSendBytes", 512 * MEBIBYTE),
            max_attachments: reader.value("Api:MaxAttachments", 50),
            max_custom_headers: reader.value("Api:MaxCustomHeaders", 50),
            max_tags: reader.value("Api:MaxTags", 10),
            session_lifetime: reader.value("Api:SessionLifetime", Duration::from_hours(12)),
            session_idle_timeout: reader.value("Api:SessionIdleTimeout", Duration::from_hours(2)),
            remembered_session_lifetime: reader.value("Api:RememberedSessionLifetime", Duration::from_hours(30 * 24)),
            cookie_security: reader.value("Api:CookieSecure", CookieSecurity::Auto),
            max_domains_per_tenant: reader.value("Api:MaxDomainsPerTenant", 200),
            max_api_keys_per_tenant: reader.value("Api:MaxApiKeysPerTenant", 100),
            max_smtp_credentials_per_tenant: reader.value("Api:MaxSmtpCredentialsPerTenant", 100),
            max_webhooks_per_tenant: reader.value("Api:MaxWebhooksPerTenant", 50),
            max_inbound_routes_per_domain: reader.value("Api:MaxInboundRoutesPerDomain", 100),
            max_mailboxes_per_tenant: reader.value("Api:MaxMailboxesPerTenant", 1000),
            max_statistics_rows: reader.value("Api:MaxStatsRows", 50_000),
            metrics_networks: networks_or_private(reader.values("Api:MetricsAllowedNetworks")),
            admin_key_networks: networks_or_private(reader.values("Api:AdminKeyAllowedNetworks")),
            admin_key_port: reader.optional("Api:AdminKeyPort"),
            administrators_need_second_factor: reader.value("Api:RequireSecondFactorForAdmins", false),
            spf_include: reader.optional("Api:SpfInclude"),
            embed_origins: reader.values("Api:EmbedOrigins"),
        }
    }

    pub(super) fn check(&self, dashboard: &DashboardSettings, problems: &mut Problems) {
        let at_least_one = [
            ("Api:MaxBodyBytes", self.max_body_size),
            ("Api:MaxSendBodyBytes", self.max_send_body_size),
            ("Api:MaxInFlightSendBytes", usize::try_from(self.max_send_memory).unwrap_or(usize::MAX)),
            ("Api:MaxAttachments", self.max_attachments),
            ("Api:MaxCustomHeaders", self.max_custom_headers),
            ("Api:MaxTags", self.max_tags),
            ("Api:MaxDomainsPerTenant", self.max_domains_per_tenant),
            ("Api:MaxApiKeysPerTenant", self.max_api_keys_per_tenant),
            ("Api:MaxSmtpCredentialsPerTenant", self.max_smtp_credentials_per_tenant),
            ("Api:MaxWebhooksPerTenant", self.max_webhooks_per_tenant),
            ("Api:MaxInboundRoutesPerDomain", self.max_inbound_routes_per_domain),
            ("Api:MaxMailboxesPerTenant", self.max_mailboxes_per_tenant),
            ("Api:MaxStatsRows", self.max_statistics_rows),
        ];
        for (key, value) in at_least_one {
            problems.add_unless(value >= 1, format!("{key} must be at least 1."));
        }

        problems.add_unless(
            self.embed_origins.iter().all(|origin| is_origin(origin)),
            "Api:EmbedOrigins must list addresses of pages without a path, such as https://shop.example.com; only \
             localhost may use http.",
        );
        problems.add_unless(!self.session_lifetime.is_zero(), "Api:SessionLifetime must be positive.");
        problems.add_unless(!self.session_idle_timeout.is_zero(), "Api:SessionIdleTimeout must be positive.");
        problems
            .add_unless(!self.remembered_session_lifetime.is_zero(), "Api:RememberedSessionLifetime must be positive.");
        problems.add_unless(
            self.admin_key_port.is_none_or(|port| port > 0 && !dashboard.uses_port(port)),
            "Api:AdminKeyPort must be a port of its own, not the one of Dashboard:HttpPort or Dashboard:HttpsPort.",
        );
    }
}

fn is_origin(text: &str) -> bool {
    let is_trusted = |url: &Url| url.scheme() == "https" || url.host_str() == Some("localhost");
    Url::parse(text).is_ok_and(|url| is_trusted(&url) && url.origin().ascii_serialization() == text)
}

fn networks_or_private(configured: Vec<IpNetwork>) -> Vec<IpNetwork> {
    if configured.is_empty() {
        PRIVATE_NETWORKS.iter().filter_map(|network| network.parse().ok()).collect()
    } else {
        configured
    }
}
