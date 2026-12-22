use std::net::{IpAddr, Ipv4Addr};

use eggmail_core::network_addresses::{is_forbidden_mail_target, is_internal_network, is_publicly_routable};

fn ip(text: &str) -> IpAddr {
    text.parse().expect(text)
}

#[test]
fn public_addresses_are_publicly_routable_in_every_form_that_embeds_them() {
    let public = [
        "8.8.8.8",
        "1.1.1.1",
        "93.184.216.34",
        "172.32.0.1",
        "172.15.255.255",
        "100.63.255.255",
        "100.128.0.1",
        "169.253.1.1",
        "2606:4700:4700::1111",
        "2a00:1450:4001:81b::200e",
        "::ffff:8.8.8.8",
        "64:ff9b::808:808",
        "2002:0808:0808::1",
    ];
    for address in public {
        assert!(is_publicly_routable(ip(address)), "{address}");
    }
}

#[test]
fn internal_reserved_and_documentation_addresses_are_not_publicly_routable() {
    let ipv4 = [
        "0.0.0.0",
        "0.1.2.3",
        "10.0.0.1",
        "10.255.255.255",
        "127.0.0.1",
        "127.255.255.254",
        "100.64.0.1",
        "100.127.255.255",
        "169.254.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.255",
        "192.0.0.1",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.0.1",
        "198.18.0.1",
        "198.19.255.255",
        "198.51.100.7",
        "203.0.113.9",
        "224.0.0.1",
        "239.255.255.255",
        "240.0.0.1",
        "255.255.255.255",
    ];
    let ipv6 = [
        "::",
        "::1",
        "fc00::1",
        "fd00:ec2::254",
        "fe80::1",
        "fe80::a9fe:a9fe",
        "fec0::1",
        "febf::1",
        "ff02::1",
        "2001:db8::1",
        "3fff::1",
        "100::1",
        "2001::1",
    ];
    let ipv4_inside_ipv6 = [
        "::ffff:127.0.0.1",
        "::ffff:7f00:1",
        "0:0:0:0:0:ffff:7f00:1",
        "::ffff:169.254.169.254",
        "::ffff:a9fe:a9fe",
        "::ffff:10.1.2.3",
        "::127.0.0.1",
        "::10.0.0.1",
        "::8.8.8.8",
        "::ffff:0:127.0.0.1",
        "::ffff:0:a9fe:a9fe",
        "64:ff9b::7f00:1",
        "64:ff9b::a9fe:a9fe",
        "64:ff9b::a00:1",
        "64:ff9b:1::1",
        "64:ff9b:1:2:3:4:7f00:1",
        "2002:7f00:1::",
        "2002:a9fe:a9fe::1",
        "2002:0a00:0001::",
        "2002:c0a8:0101::1",
    ];
    for address in ipv4.iter().chain(&ipv6).chain(&ipv4_inside_ipv6) {
        assert!(!is_publicly_routable(ip(address)), "{address}");
    }
}

#[test]
fn internal_networks_are_the_addresses_an_mx_may_not_name() {
    let internal = [
        "10.1.2.3",
        "172.20.0.1",
        "192.168.5.5",
        "169.254.169.254",
        "100.100.100.200",
        "127.0.0.1",
        "::1",
        "fd12::1",
        "fe80::1",
        "::ffff:192.168.1.1",
        "64:ff9b::c0a8:101",
        "2002:0a00:0001::",
    ];
    for address in internal {
        assert!(is_internal_network(ip(address)), "{address}");
    }

    for address in ["93.184.216.34", "192.0.2.1", "2001:db8::1", "224.0.0.1", "2606:4700:4700::1111"] {
        assert!(!is_internal_network(ip(address)), "{address}");
    }
}

#[test]
fn a_mail_host_named_by_a_recipient_domain_is_public_or_documentation() {
    let allowed = [
        "93.184.216.34",
        "2606:4700:4700::1111",
        "::ffff:8.8.8.8",
        "64:ff9b::808:808",
        "192.0.2.1",
        "198.51.100.7",
        "203.0.113.9",
        "2001:db8::1",
        "3fff::1",
        "::ffff:0:8.8.8.8",
    ];
    let forbidden = [
        "10.0.0.1",
        "169.254.169.254",
        "127.0.0.1",
        "198.18.0.1",
        "192.88.99.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::8.8.8.8",
        "64:ff9b:1::1",
        "2001::1",
        "100::1",
        "ff02::1",
        "fd00::1",
        "fe80::1",
        "fec0::1",
        "2002:0a00:0001::",
        "64:ff9b::a9fe:a9fe",
    ];
    for address in allowed {
        assert!(!is_forbidden_mail_target(ip(address)), "{address}");
    }

    for address in forbidden {
        assert!(is_forbidden_mail_target(ip(address)), "{address}");
    }
}

#[test]
fn both_edges_of_every_internal_block_are_refused_plain_and_embedded() {
    let blocks = [
        ("10.0.0.0", "10.255.255.255"),
        ("172.16.0.0", "172.31.255.255"),
        ("192.168.0.0", "192.168.255.255"),
        ("127.0.0.0", "127.255.255.255"),
        ("169.254.0.0", "169.254.255.255"),
        ("100.64.0.0", "100.127.255.255"),
        ("0.0.0.0", "0.255.255.255"),
    ];
    for edge in blocks.into_iter().flat_map(|(first, last)| [first, last]) {
        let v4: Ipv4Addr = edge.parse().expect(edge);
        let [a, b, c, d] = v4.octets();
        let groups = format!("{a:02x}{b:02x}:{c:02x}{d:02x}");
        assert!(!is_publicly_routable(IpAddr::V4(v4)), "{edge}");
        for embedded in [format!("::ffff:{groups}"), format!("64:ff9b::{groups}"), format!("2002:{groups}::")] {
            assert!(!is_publicly_routable(ip(&embedded)), "{embedded}");
        }
    }
}
