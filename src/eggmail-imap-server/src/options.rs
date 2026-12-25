use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::IpNetwork;
use rustls::server::ResolvesServerCert;

#[derive(Debug, Clone)]
pub struct ImapOptions {
    pub host_name: String,
    pub product_name: String,
    pub address: IpAddr,
    pub port: u16,
    pub certificates: Arc<dyn ResolvesServerCert>,
    pub max_connections: usize,
    pub max_connections_per_network: usize,
    pub max_memory: u64,
    pub max_memory_per_network: u64,
    pub max_message_size: u64,
    pub max_failed_sign_ins: usize,
    pub sign_in_failure_delay: Duration,
    pub tls_handshake_timeout: Duration,
    pub sign_in_timeout: Duration,
    pub inactivity_timeout: Duration,
    pub write_timeout: Duration,
    pub access_check_interval: Duration,
    pub idle_notice_interval: Duration,
    pub proxy_networks: Vec<IpNetwork>,
}

impl ImapOptions {
    pub fn new(port: u16, certificates: Arc<dyn ResolvesServerCert>) -> Self {
        Self {
            host_name: "localhost".to_owned(),
            product_name: "EggMail".to_owned(),
            address: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            port,
            certificates,
            max_connections: 5000,
            max_connections_per_network: 200,
            max_memory: 256 * 1024 * 1024,
            max_memory_per_network: 128 * 1024 * 1024,
            max_message_size: 25 * 1024 * 1024,
            max_failed_sign_ins: 3,
            sign_in_failure_delay: Duration::from_secs(1),
            tls_handshake_timeout: Duration::from_secs(30),
            sign_in_timeout: Duration::from_mins(1),
            inactivity_timeout: Duration::from_mins(30),
            write_timeout: Duration::from_mins(2),
            access_check_interval: Duration::from_secs(30),
            idle_notice_interval: Duration::from_mins(2),
            proxy_networks: Vec::new(),
        }
    }
}
