use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::SystemClock;
use eggmail_dns::system::SystemDns;
use eggmail_server::dns_client;

use crate::settings_rig::{names_a_problem, valid};

fn addresses(texts: &[&str]) -> Vec<SocketAddr> {
    texts.iter().map(|text| text.parse().expect("an address with a port")).collect()
}

fn of_the_system() -> SystemDns {
    let timeout = Some(Duration::from_secs(9));
    SystemDns { servers: addresses(&["192.0.2.53:53"]), timeout, attempts: Some(4), source: "a test".to_owned() }
}

#[test]
fn configured_servers_replace_those_of_the_system() {
    let settings = valid(&[
        ("Dns:Servers", "127.0.0.1:5353 192.0.2.1, ::1; [2001:db8::1]:5300"),
        ("Dns:RequestDnssec", "false"),
        ("Dns:TrustAuthenticatedData", "true"),
    ]);
    let options = dns_client::options_of(&settings.dns, || panic!("the system is not asked"));
    let options = options.expect("the servers are valid");
    let expected = addresses(&["127.0.0.1:5353", "192.0.2.1:53", "[::1]:53", "[2001:db8::1]:5300"]);
    assert_eq!(options.servers, expected);
    assert_eq!((options.request_dnssec_ok, options.trust_authenticated_data), (false, true));
}

#[test]
fn the_servers_and_times_of_the_system_are_the_default() {
    let options = dns_client::options_of(&valid(&[]).dns, of_the_system).expect("the servers are valid");
    assert_eq!(options.servers, addresses(&["192.0.2.53:53"]));
    assert_eq!((options.attempt_timeout, options.attempts), (Duration::from_secs(9), 4));
    assert_eq!((options.request_dnssec_ok, options.trust_authenticated_data), (true, false));
    assert_eq!(options.validate(), Ok(()));
}

#[test]
fn a_server_that_is_no_address_is_a_bad_setting() {
    for server in ["dns.example.com", "192.0.2.1:port", "192.0.2.1:0", "[::1]"] {
        names_a_problem(&[("Dns:Servers", server)], &format!("Dns:Servers entry '{server}' is not an IP address"));
    }
}

#[tokio::test]
async fn a_client_is_made_for_this_machine() {
    let client = dns_client::create(&valid(&[]).dns, Arc::new(SystemClock)).expect("a client is made");
    assert!(!client.options().servers.is_empty());
}
