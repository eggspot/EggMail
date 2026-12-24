pub mod corpus;
pub mod dictionary;
mod mutator;
mod runtime;
mod same_everywhere;
mod targets;
mod text;

pub use mutator::Mutator;
pub use runtime::wait_for;
pub use same_everywhere::SameEverywhere;
pub use targets::bounce_tokens::{active_key, issued_local_parts, retired_key};
pub use targets::message_builder::build_message;
pub use targets::smtp_client::{Conversation, Ending, converse};
pub use targets::smtp_session::transcript;
pub use text::{latin1, utf8_or_latin1};

const KIB: usize = 1024;

#[derive(Debug, Clone, Copy)]
pub struct FuzzTarget {
    pub name: &'static str,
    pub run: fn(&[u8]),
    pub max_length: usize,
    pub mutations: usize,
    pub uses_network: bool,
}

impl FuzzTarget {
    const fn new(name: &'static str, run: fn(&[u8]), max_length: usize, mutations: usize) -> Self {
        Self { name, run, max_length, mutations, uses_network: false }
    }

    const fn over_network(name: &'static str, run: fn(&[u8]), max_length: usize, mutations: usize) -> Self {
        Self { uses_network: true, ..Self::new(name, run, max_length, mutations) }
    }
}

pub const TARGETS: [FuzzTarget; 23] = [
    FuzzTarget::new("auth-headers", targets::auth_headers::run, 64 * KIB, 120_000),
    FuzzTarget::new("calendar", targets::calendar::run, 32 * KIB, 20_000),
    FuzzTarget::new("dane", targets::dane::run, 16 * KIB, 6_000),
    FuzzTarget::new("dav", targets::dav::run, 64 * KIB, 60_000),
    FuzzTarget::new("dkim", targets::dkim::run, 128 * KIB, 100_000),
    FuzzTarget::new("dmarc-aggregate", targets::dmarc_aggregate::run, 128 * KIB, 70_000),
    FuzzTarget::new("dns-message", targets::dns_message::run, 70_000, 100_000),
    FuzzTarget::new("dsn-arf", targets::inbound_reports::run, 128 * KIB, 120_000),
    FuzzTarget::new("eightbit-downgrade", targets::eight_bit_downgrade::run, 128 * KIB, 60_000),
    FuzzTarget::new("imap-command", targets::imap_command::run, 16 * KIB, 120_000),
    FuzzTarget::new("imported-mail", targets::imported_mail::run, 64 * KIB, 70_000),
    FuzzTarget::new("message-builder", targets::message_builder::run, 64 * KIB, 40_000),
    FuzzTarget::new("mime", targets::mime::run, 128 * KIB, 70_000),
    FuzzTarget::new("mta-sts", targets::mta_sts::run, 80 * KIB, 140_000),
    FuzzTarget::new("office-file", targets::office_file::run, 32 * KIB, 30_000),
    FuzzTarget::new("passkey", targets::passkey::run, 8 * KIB, 100_000),
    FuzzTarget::new("proxy-header", targets::proxy_header::run, 5 * KIB, 150_000),
    FuzzTarget::over_network("smtp-client", targets::smtp_client::run, 32 * KIB, 4_000),
    FuzzTarget::new("smtp-protocol", targets::smtp_protocol::run, 256 * KIB, 70_000),
    FuzzTarget::over_network("smtp-session", targets::smtp_session::run, 64 * KIB, 10_000),
    FuzzTarget::new("spf", targets::spf::run, 16 * KIB, 120_000),
    FuzzTarget::new("tls-rpt", targets::tls_rpt::run, 8 * KIB, 240_000),
    FuzzTarget::new("verp", targets::bounce_tokens::run, 4 * KIB, 150_000),
];

const PLANTED_DEFECTS: [FuzzTarget; 2] = [
    FuzzTarget::new("selftest-crash", targets::planted_defects::crash, KIB, 0),
    FuzzTarget::new("selftest-hang", targets::planted_defects::hang, KIB, 0),
];

pub fn find(name: &str) -> Option<FuzzTarget> {
    TARGETS.iter().chain(&PLANTED_DEFECTS).find(|target| target.name == name).copied()
}
