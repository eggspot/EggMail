use std::net::IpAddr;
use std::sync::Arc;

use eggmail_auth::spf::{SpfEvaluator, SpfOptions, SpfRequest, SpfResult};
use eggmail_core::SystemClock;
use eggmail_dns::DnsResolver;

use crate::zone::zone;

pub(crate) const HELO: &str = "helo.example.net";

pub(crate) fn ip(address: &str) -> IpAddr {
    address.parse().expect("an IP address")
}

pub(crate) fn request(client_ip: &str, domain: &str, sender: &str) -> SpfRequest {
    SpfRequest {
        client_ip: ip(client_ip),
        domain: domain.to_owned(),
        sender: sender.to_owned(),
        helo_domain: HELO.to_owned(),
    }
}

pub(crate) fn usual_request() -> SpfRequest {
    request("192.0.2.3", "example.com", "u@example.com")
}

pub(crate) fn evaluator_with(dns: impl DnsResolver + 'static, options: SpfOptions) -> SpfEvaluator {
    SpfEvaluator::new(Arc::new(dns), Arc::new(SystemClock), options)
}

pub(crate) fn evaluator(lines: &[&str], options: SpfOptions) -> SpfEvaluator {
    SpfEvaluator::new(zone(lines), Arc::new(SystemClock), options)
}

pub(crate) async fn check(lines: &[&str], options: SpfOptions) -> SpfResult {
    evaluator(lines, options).check(&usual_request()).await
}
