use std::net::IpAddr;

use eggmail_core::IpNetwork;

fn address(text: &str) -> IpAddr {
    text.parse().expect("an address")
}

#[test]
fn a_network_contains_exactly_its_addresses() {
    let cases = [
        ("10.0.0.0/8", "10.255.255.255", true),
        ("10.0.0.0/8", "11.0.0.0", false),
        ("192.168.1.128/25", "192.168.1.200", true),
        ("192.168.1.128/25", "192.168.1.100", false),
        ("fd00::/8", "fd12::1", true),
        ("fd00::/8", "fe00::1", false),
        ("127.0.0.1", "127.0.0.1", true),
        ("127.0.0.1", "127.0.0.2", false),
        ("0.0.0.0/0", "203.0.113.7", true),
        ("::/0", "2001:db8::1", true),
        ("0.0.0.0/0", "2001:db8::1", false),
        ("10.1.0.0/16", "::ffff:10.1.2.3", true),
        ("::ffff:10.1.0.0/16", "10.1.2.3", true),
    ];
    for (network, tested, expected) in cases {
        let network: IpNetwork = network.parse().expect("a network");
        assert_eq!(network.contains(address(tested)), expected, "{tested} in {network}");
    }
}

#[test]
fn text_that_is_no_network_is_refused() {
    for text in
        ["", "10.0.0.0/33", "fd00::/129", "10.0.0.0/", "10.0.0.0/+8", "10.0.0/8", "example.com/8", "10.0.0.0/8/8"]
    {
        assert!(text.parse::<IpNetwork>().is_err(), "{text}");
    }
}

#[test]
fn a_network_is_written_in_cidr_form() {
    for (text, expected) in [("10.0.0.0/8", "10.0.0.0/8"), ("::1", "::1/128"), ("192.0.2.1", "192.0.2.1/32")] {
        assert_eq!(text.parse::<IpNetwork>().expect("a network").to_string(), expected);
    }
}
