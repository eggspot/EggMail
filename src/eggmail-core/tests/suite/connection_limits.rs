use std::net::IpAddr;

use eggmail_core::ConnectionLimits;

fn address(text: &str) -> IpAddr {
    text.parse().expect("an address")
}

#[test]
fn an_ipv6_client_counts_by_its_64_bit_network_and_a_mapped_address_as_ipv4() {
    let limits = ConnectionLimits::new(100, 2);
    let cases = [
        ("2001:db8:1:2::1", true),
        ("2001:db8:1:2:ffff::2", true),
        ("2001:db8:1:2:abcd::3", false),
        ("2001:db8:1:3::1", true),
        ("203.0.113.9", true),
        ("::ffff:203.0.113.9", true),
        ("203.0.113.9", false),
    ];
    let permits: Vec<_> = cases
        .iter()
        .map(|(client, is_admitted)| {
            let permit = limits.admit(address(client));
            assert_eq!(permit.is_some(), *is_admitted, "{client}");
            permit
        })
        .collect();
    assert_eq!(limits.open_connections(), 5);
    drop(permits);
    assert_eq!(limits.open_connections(), 0);
}

#[test]
fn the_total_is_limited_and_a_closed_connection_makes_room() {
    let limits = ConnectionLimits::new(2, 100);
    let first = limits.admit(address("192.0.2.1"));
    let second = limits.admit(address("192.0.2.2"));
    assert!(first.is_some() && second.is_some());
    assert!(limits.admit(address("192.0.2.3")).is_none());
    drop(first);
    assert!(limits.admit(address("192.0.2.3")).is_some());
}
