use std::net::{IpAddr, SocketAddr};

use super::problems::Problems;
use super::reader::SettingsReader;

const DNS_PORT: u16 = 53;

#[derive(Debug, Clone)]
pub struct DnsSettings {
    pub servers: Vec<String>,
    pub requests_dnssec: bool,
    pub trusts_authenticated_data: bool,
}

impl DnsSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            servers: reader.values("Dns:Servers"),
            requests_dnssec: reader.value("Dns:RequestDnssec", true),
            trusts_authenticated_data: reader.value("Dns:TrustAuthenticatedData", false),
        }
    }

    pub fn server_addresses(&self) -> Result<Vec<SocketAddr>, String> {
        let addresses = self.servers.iter().map(|server| {
            address_of(server.trim())
                .ok_or_else(|| format!("Dns:Servers entry '{server}' is not an IP address with an optional port."))
        });
        addresses.collect()
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        if let Err(problem) = self.server_addresses() {
            problems.add(problem);
        }
    }
}

fn address_of(server: &str) -> Option<SocketAddr> {
    let without_port = server.parse::<IpAddr>().map(|address| SocketAddr::new(address, DNS_PORT));
    without_port.or_else(|_| server.parse()).ok().filter(|address| address.port() != 0)
}
