use eggmail_tls::reporting::{MAX_ENDPOINTS, ReportEndpoint, parse_endpoint, parse_endpoints};

use crate::text::utf8_or_latin1;

pub(crate) fn run(input: &[u8]) {
    let text = utf8_or_latin1(input);
    if let Some(endpoints) = parse_endpoints(&text) {
        assert!((1..=MAX_ENDPOINTS).contains(&endpoints.len()), "{} endpoints", endpoints.len());
        endpoints.iter().for_each(check);
    }

    if let Some(endpoint) = parse_endpoint(&text) {
        check(&endpoint);
    }
}

fn check(endpoint: &ReportEndpoint) {
    match endpoint {
        ReportEndpoint::Mailbox(address) => assert!(!address.is_empty(), "a mailbox without an address"),
        ReportEndpoint::Https(url) => assert!(!url.host().is_empty(), "a URL without a host"),
    }
}
