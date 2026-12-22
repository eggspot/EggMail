use std::error::Error;
use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use crate::query::{DEFAULT_UDP_PAYLOAD_SIZE, MIN_UDP_PAYLOAD_SIZE};
use crate::system::SystemDns;

#[derive(Debug, Clone, PartialEq)]
pub struct DnsResolverOptions {
    pub servers: Vec<SocketAddr>,
    pub attempt_timeout: Duration,
    pub backoff_multiplier: f64,
    pub max_attempt_timeout: Duration,
    pub query_timeout: Duration,
    pub attempts: u32,
    pub enable_tcp_fallback: bool,
    pub edns_udp_payload_size: Option<u16>,
    pub request_dnssec_ok: bool,
    pub trust_authenticated_data: bool,
    pub checking_disabled: bool,
    pub randomize_name_case: bool,
    pub max_cache_entries: usize,
    pub min_cache_ttl: Duration,
    pub max_cache_ttl: Duration,
    pub negative_cache_max_ttl: Duration,
    pub default_negative_ttl: Duration,
    pub max_cname_depth: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidDnsOptions(pub &'static str);

impl fmt::Display for InvalidDnsOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Invalid DNS resolver option: {}.", self.0)
    }
}

impl Error for InvalidDnsOptions {}

impl Default for DnsResolverOptions {
    fn default() -> Self {
        Self {
            servers: Vec::new(),
            attempt_timeout: Duration::from_secs(2),
            backoff_multiplier: 2.0,
            max_attempt_timeout: Duration::from_secs(8),
            query_timeout: Duration::from_secs(30),
            attempts: 3,
            enable_tcp_fallback: true,
            edns_udp_payload_size: Some(DEFAULT_UDP_PAYLOAD_SIZE),
            request_dnssec_ok: false,
            trust_authenticated_data: false,
            checking_disabled: false,
            randomize_name_case: false,
            max_cache_entries: 10_000,
            min_cache_ttl: Duration::from_secs(5),
            max_cache_ttl: Duration::from_secs(24 * 60 * 60),
            negative_cache_max_ttl: Duration::from_secs(5 * 60),
            default_negative_ttl: Duration::from_secs(30),
            max_cname_depth: 8,
        }
    }
}

impl DnsResolverOptions {
    pub fn for_system(system: SystemDns) -> Self {
        let defaults = Self::default();
        let attempt_timeout = system.timeout.unwrap_or(defaults.attempt_timeout);
        Self {
            servers: system.servers,
            attempt_timeout,
            max_attempt_timeout: defaults.max_attempt_timeout.max(attempt_timeout),
            attempts: system.attempts.unwrap_or(defaults.attempts),
            ..defaults
        }
    }

    pub fn validate(&self) -> Result<(), InvalidDnsOptions> {
        let rules = [
            (self.attempt_timeout > Duration::ZERO, "the attempt timeout must be longer than zero"),
            (
                self.max_attempt_timeout >= self.attempt_timeout,
                "the longest attempt timeout must not be shorter than the attempt timeout",
            ),
            ((1.0..=16.0).contains(&self.backoff_multiplier), "the backoff multiplier must be between 1 and 16"),
            (self.query_timeout > Duration::ZERO, "the query timeout must be longer than zero"),
            ((1..=10).contains(&self.attempts), "the number of attempts must be between 1 and 10"),
            (
                self.edns_udp_payload_size.is_none_or(|size| size >= MIN_UDP_PAYLOAD_SIZE),
                "the UDP payload size must be at least 512 bytes",
            ),
            (self.max_cache_ttl >= self.min_cache_ttl, "the longest cache time must not be shorter than the shortest"),
            (self.max_cname_depth <= 32, "at most 32 CNAME records may be followed"),
        ];
        rules.into_iter().find(|(holds, _)| !holds).map_or(Ok(()), |(_, rule)| Err(InvalidDnsOptions(rule)))
    }
}
