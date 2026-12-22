use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;

pub const DEFAULT_RESOLV_CONF: &str = "/etc/resolv.conf";
const DNS_PORT: u16 = 53;
const PUBLIC_RESOLVERS: [IpAddr; 2] =
    [IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemDns {
    pub servers: Vec<SocketAddr>,
    pub timeout: Option<Duration>,
    pub attempts: Option<u32>,
    pub source: String,
}

impl SystemDns {
    pub fn discover(resolv_conf: &Path, adapter_servers: &[IpAddr], allow_public_fallback: bool) -> Self {
        let mut system = Self::read(resolv_conf).unwrap_or_default();
        if !system.servers.is_empty() {
            return system;
        }

        for address in adapter_servers.iter().filter(|address| !is_placeholder(**address)) {
            system.add_server(SocketAddr::new(*address, DNS_PORT));
        }

        if !system.servers.is_empty() {
            "network-interfaces".clone_into(&mut system.source);
            return system;
        }

        "fallback".clone_into(&mut system.source);
        system.add_server(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), DNS_PORT));
        if allow_public_fallback {
            PUBLIC_RESOLVERS.iter().for_each(|address| system.add_server(SocketAddr::new(*address, DNS_PORT)));
        }

        system
    }

    pub fn read(resolv_conf: &Path) -> Option<Self> {
        let text = fs::read_to_string(resolv_conf).ok()?;
        Some(Self::parse(&text, &resolv_conf.display().to_string()))
    }

    pub fn parse(text: &str, source: &str) -> Self {
        let mut system = Self { source: source.to_owned(), ..Self::default() };
        for line in text.lines() {
            let line = line.split(['#', ';']).next().unwrap_or_default();
            let mut words = line.split_whitespace();
            match words.next() {
                Some("nameserver") => {
                    let server = words.next().and_then(parse_server);
                    server.into_iter().for_each(|server| system.add_server(server));
                }
                Some("options") => words.for_each(|option| system.apply_option(option)),
                _ => {}
            }
        }

        system
    }

    fn apply_option(&mut self, option: &str) {
        let Some((name, Ok(value))) = option.split_once(':').map(|(name, value)| (name, value.parse::<u32>())) else {
            return;
        };
        match name {
            "timeout" => self.timeout = Some(Duration::from_secs(value.clamp(1, 30).into())),
            "attempts" => self.attempts = Some(value.clamp(1, 5)),
            _ => {}
        }
    }

    fn add_server(&mut self, server: SocketAddr) {
        if !self.servers.contains(&server) {
            self.servers.push(server);
        }
    }
}

fn parse_server(text: &str) -> Option<SocketAddr> {
    if let Some((address, zone)) = text.split_once('%') {
        let scope = zone.parse().ok().or_else(|| interface_index(zone))?;
        return format!("[{address}%{scope}]:{DNS_PORT}").parse().ok();
    }

    let address: IpAddr = text.parse().ok()?;
    (!address.is_unspecified()).then(|| SocketAddr::new(address, DNS_PORT))
}

fn interface_index(name: &str) -> Option<u32> {
    let is_plain_name = name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    let index = is_plain_name.then(|| fs::read_to_string(format!("/sys/class/net/{name}/ifindex")).ok())??;
    index.trim().parse().ok()
}

fn is_placeholder(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_unspecified(),
        IpAddr::V6(v6) => v6.is_unspecified() || v6.segments()[0] & 0xFFC0 == 0xFEC0,
    }
}
