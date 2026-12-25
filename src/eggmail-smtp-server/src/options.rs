use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::IpNetwork;
use rustls::server::ResolvesServerCert;

use crate::mail_gate::MailGate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenerMode {
    StartTls,
    Implicit,
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenerRole {
    Submission,
    Bounce,
    Inbound,
}

#[derive(Debug, Clone)]
pub struct ListenerOptions {
    pub name: String,
    pub address: IpAddr,
    pub port: u16,
    pub mode: ListenerMode,
    pub role: ListenerRole,
    pub requires_auth: bool,
    pub allows_insecure_auth: bool,
    pub max_message_size: Option<u64>,
    pub max_recipients: Option<usize>,
    pub max_connections: Option<usize>,
    pub max_memory: Option<u64>,
    pub max_memory_per_network: Option<u64>,
    pub max_session_duration: Option<Duration>,
}

impl ListenerOptions {
    pub fn new(name: &str, port: u16, mode: ListenerMode, role: ListenerRole) -> Self {
        Self {
            name: name.to_owned(),
            address: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            port,
            mode,
            role,
            requires_auth: role == ListenerRole::Submission,
            allows_insecure_auth: false,
            max_message_size: None,
            max_recipients: None,
            max_connections: None,
            max_memory: None,
            max_memory_per_network: None,
            max_session_duration: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServerOptions {
    pub host_name: String,
    pub product_name: String,
    pub max_message_size: u64,
    pub max_recipients: usize,
    pub max_line_length: usize,
    pub max_errors_per_session: usize,
    pub max_messages_per_session: usize,
    pub greeting_timeout: Duration,
    pub command_timeout: Duration,
    pub data_timeout: Duration,
    pub max_data_duration: Duration,
    pub tls_handshake_timeout: Duration,
    pub auth_failure_delay: Duration,
    pub max_connections: usize,
    pub max_connections_per_network: usize,
    pub max_memory: u64,
    pub offers_pipelining: bool,
    pub offers_chunking: bool,
    pub offers_smtp_utf8: bool,
    pub offers_eight_bit_mime: bool,
    pub offers_enhanced_status_codes: bool,
    pub rejects_nul: bool,
    pub certificates: Option<Arc<dyn ResolvesServerCert>>,
    pub mail_gate: MailGate,
    pub proxy_networks: Vec<IpNetwork>,
    pub listeners: Vec<ListenerOptions>,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            host_name: "localhost".to_owned(),
            product_name: "EggMail".to_owned(),
            max_message_size: 25 * 1024 * 1024,
            max_recipients: 50,
            max_line_length: 2048,
            max_errors_per_session: 10,
            max_messages_per_session: 1000,
            greeting_timeout: Duration::from_secs(30),
            command_timeout: Duration::from_secs(5 * 60),
            data_timeout: Duration::from_secs(3 * 60),
            max_data_duration: Duration::from_secs(15 * 60),
            tls_handshake_timeout: Duration::from_secs(30),
            auth_failure_delay: Duration::from_secs(1),
            max_connections: 2000,
            max_connections_per_network: 100,
            max_memory: 512 * 1024 * 1024,
            offers_pipelining: true,
            offers_chunking: true,
            offers_smtp_utf8: true,
            offers_eight_bit_mime: true,
            offers_enhanced_status_codes: true,
            rejects_nul: true,
            certificates: None,
            mail_gate: MailGate::default(),
            proxy_networks: Vec::new(),
            listeners: Vec::new(),
        }
    }
}
