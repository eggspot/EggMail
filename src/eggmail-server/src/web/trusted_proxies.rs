use std::net::{IpAddr, SocketAddr};

use eggmail_core::IpNetwork;
use http::{HeaderMap, HeaderName, HeaderValue};

use crate::api::call::ClientConnection;

const CLIENT_ADDRESSES: HeaderName = HeaderName::from_static("x-forwarded-for");
const CLIENT_PROTOCOL: HeaderName = HeaderName::from_static("x-forwarded-proto");

#[derive(Debug, Clone, Default)]
pub struct TrustedProxies {
    networks: Vec<IpNetwork>,
}

impl TrustedProxies {
    pub fn new(networks: Vec<IpNetwork>) -> Self {
        Self { networks }
    }

    pub fn client_behind(&self, connection: ClientConnection, headers: &HeaderMap) -> ClientConnection {
        if connection.is_on_admin_key_port || !self.include(connection.address) {
            return connection;
        }

        let is_encrypted = last_entry(headers, &CLIENT_PROTOCOL)
            .map_or(connection.is_encrypted, |protocol| protocol.eq_ignore_ascii_case("https"));
        ClientConnection { address: self.nearest_stranger(connection.address, headers), is_encrypted, ..connection }
    }

    fn include(&self, address: IpAddr) -> bool {
        self.networks.iter().any(|network| network.contains(address))
    }

    fn nearest_stranger(&self, proxy: IpAddr, headers: &HeaderMap) -> IpAddr {
        let mut nearest = proxy;
        for value in headers.get_all(CLIENT_ADDRESSES).iter().rev() {
            for entry in entries_from_the_last(value) {
                let Some(address) = parse_address(entry) else {
                    return nearest;
                };
                nearest = address;
                if !self.include(address) {
                    return nearest;
                }
            }
        }

        nearest
    }
}

fn entries_from_the_last(value: &HeaderValue) -> impl Iterator<Item = &str> {
    value.to_str().unwrap_or("unreadable").rsplit(',').map(str::trim)
}

fn last_entry<'h>(headers: &'h HeaderMap, name: &HeaderName) -> Option<&'h str> {
    headers.get_all(name).iter().next_back().and_then(|value| entries_from_the_last(value).next())
}

fn parse_address(entry: &str) -> Option<IpAddr> {
    let with_port = || entry.parse::<SocketAddr>().ok().map(|address| address.ip());
    entry.parse::<IpAddr>().ok().or_else(with_port).map(|address| address.to_canonical())
}
