use std::time::Duration;

use eggmail_dns::{DnsResolverOptions, SystemDns, UdpTcpTransport};

#[test]
fn the_defaults_are_valid_and_careful() {
    let options = DnsResolverOptions::default();
    assert_eq!(options.validate(), Ok(()));
    assert_eq!((options.edns_udp_payload_size, options.max_cname_depth), (Some(1232), 8));
    assert!(!options.trust_authenticated_data && !options.request_dnssec_ok);
}

#[test]
fn values_out_of_range_are_refused() {
    let defaults = DnsResolverOptions::default;
    let day = Duration::from_secs(86_400);
    let invalid = [
        DnsResolverOptions { attempts: 0, ..defaults() },
        DnsResolverOptions { attempts: 11, ..defaults() },
        DnsResolverOptions { attempt_timeout: Duration::ZERO, ..defaults() },
        DnsResolverOptions { max_attempt_timeout: Duration::from_secs(1), ..defaults() },
        DnsResolverOptions { query_timeout: Duration::ZERO, ..defaults() },
        DnsResolverOptions { backoff_multiplier: 0.5, ..defaults() },
        DnsResolverOptions { edns_udp_payload_size: Some(100), ..defaults() },
        DnsResolverOptions { min_cache_ttl: 2 * day, ..defaults() },
        DnsResolverOptions { max_cname_depth: 33, ..defaults() },
    ];
    for options in invalid {
        assert!(options.validate().is_err(), "{options:?}");
    }

    assert!(UdpTcpTransport::new(defaults()).is_err(), "a transport needs a server");
}

#[test]
fn the_settings_of_the_system_replace_the_defaults() {
    let system = SystemDns::parse("nameserver 192.0.2.1\noptions timeout:9 attempts:2", "test");
    let options = DnsResolverOptions::for_system(system);
    assert_eq!(options.servers, ["192.0.2.1:53".parse().expect("an address")]);
    assert_eq!((options.attempt_timeout, options.attempts), (Duration::from_secs(9), 2));
    assert_eq!(options.validate(), Ok(()));
}
