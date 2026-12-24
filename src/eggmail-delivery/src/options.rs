use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_dsn::ReturnedContent;
use eggmail_policy::InvalidOption;
use uuid::Uuid;

const SMTP_PORT: u16 = 25;
const MINUTE: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(24 * 3_600);

#[derive(Clone)]
pub struct PortOfHost(Arc<dyn Fn(&str) -> u16 + Send + Sync>);

impl PortOfHost {
    pub fn always(port: u16) -> Self {
        Self::new(move |_| port)
    }

    pub fn new(port_of: impl Fn(&str) -> u16 + Send + Sync + 'static) -> Self {
        Self(Arc::new(port_of))
    }

    pub(crate) fn of(&self, mx_host: &str) -> u16 {
        (self.0)(mx_host)
    }
}

impl fmt::Debug for PortOfHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PortOfHost")
    }
}

#[derive(Debug, Clone)]
pub struct DeliveryOptions {
    pub owner: String,
    pub host_name: String,
    pub max_concurrent_groups: usize,
    pub max_tenant_share_percent: usize,
    pub claim_batch_size: usize,
    pub lease: Duration,
    pub idle_poll: Duration,
    pub expiry_sweep_interval: Duration,
    pub config_refresh_interval: Duration,
    pub remote_port: PortOfHost,
    pub max_recipients_per_transaction: usize,
    pub max_mx_hosts_per_attempt: usize,
    pub max_addresses_per_host: usize,
    pub bounce_domain: Option<String>,
    pub reports_bounces_of_smtp_submissions: bool,
    pub reports_bounces_of_api_submissions: bool,
    pub returned_content: ReturnedContent,
    pub bounce_report_lifetime: Duration,
    pub retries_full_mailboxes: bool,
    pub public_sending_address: Option<IpAddr>,
    pub reports_non_public_sending_address: bool,
}

impl DeliveryOptions {
    pub fn new(host_name: &str) -> Self {
        let host_name = host_name.to_ascii_lowercase();
        let random = Uuid::new_v4().simple().to_string();
        Self {
            owner: format!("{host_name}:{}", &random[..8]),
            host_name,
            max_concurrent_groups: 64,
            max_tenant_share_percent: 75,
            claim_batch_size: 200,
            lease: 15 * MINUTE,
            idle_poll: Duration::from_secs(1),
            expiry_sweep_interval: Duration::from_secs(30),
            config_refresh_interval: Duration::from_secs(30),
            remote_port: PortOfHost::always(SMTP_PORT),
            max_recipients_per_transaction: 100,
            max_mx_hosts_per_attempt: 5,
            max_addresses_per_host: 2,
            bounce_domain: None,
            reports_bounces_of_smtp_submissions: true,
            reports_bounces_of_api_submissions: false,
            returned_content: ReturnedContent::Headers,
            bounce_report_lifetime: 2 * DAY,
            retries_full_mailboxes: true,
            public_sending_address: None,
            reports_non_public_sending_address: false,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), InvalidOption> {
        InvalidOption::unless(!self.owner.trim().is_empty(), "the owner of delivery leases needs a name")?;
        let limits = [
            self.max_concurrent_groups,
            self.claim_batch_size,
            self.max_recipients_per_transaction,
            self.max_mx_hosts_per_attempt,
            self.max_addresses_per_host,
        ];
        InvalidOption::unless(!limits.contains(&0), "the delivery limits must be at least 1")?;
        InvalidOption::unless(
            (1..=100).contains(&self.max_tenant_share_percent),
            "the share of a tenant must be between 1 and 100 percent",
        )?;
        let intervals = [self.lease, self.idle_poll, self.expiry_sweep_interval, self.config_refresh_interval];
        InvalidOption::unless(!intervals.contains(&Duration::ZERO), "the delivery intervals must be positive")
    }
}
