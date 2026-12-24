use std::net::{IpAddr, SocketAddr};

use eggmail_smtp_client::Target;
use eggmail_tls::TlsRequirements;

use super::SendingFrom;

fn from() -> SendingFrom {
    SendingFrom { address: "192.0.2.9".parse().unwrap(), host_name: "out2.example.com".to_owned() }
}

fn target(address: &str) -> Target {
    Target::new(address.parse().unwrap(), TlsRequirements::encrypted("mx.example"))
}

#[test]
fn a_chosen_address_is_used_with_its_own_name() {
    let chosen = SendingFrom::apply(Some(&from()), target("198.51.100.1:25"));

    assert_eq!(chosen.local_address, Some("192.0.2.9".parse().unwrap()));
    assert_eq!(chosen.host_name.as_deref(), Some("out2.example.com"));
}

#[test]
fn a_host_of_the_other_address_family_is_reached_the_usual_way() {
    assert_eq!(SendingFrom::apply(Some(&from()), target("[2001:db8::1]:25")), target("[2001:db8::1]:25"));
    assert_eq!(SendingFrom::apply(None, target("198.51.100.1:25")), target("198.51.100.1:25"));
}

#[test]
fn hosts_the_chosen_address_reaches_are_asked_first() {
    let addresses: Vec<IpAddr> =
        ["2001:db8::1", "198.51.100.1", "198.51.100.2"].map(|address| address.parse().unwrap()).to_vec();
    let order = |from: Option<&SendingFrom>| {
        SendingFrom::reachable_first(from, &addresses, 25).iter().map(SocketAddr::ip).collect::<Vec<_>>()
    };

    assert_eq!(order(None), addresses);
    assert_eq!(order(Some(&from())), [addresses[1], addresses[2], addresses[0]]);
}
