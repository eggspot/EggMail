pub mod abort;
pub mod clock;
pub mod connection_limits;
pub mod email_address;
pub mod futures;
pub mod hex;
pub mod host_names;
pub mod https;
pub mod ids;
pub mod in_flight;
pub mod ip_network;
pub mod jitter;
pub mod listening;
pub mod log;
pub mod memory;
pub mod message_trace;
pub mod metrics;
pub mod network_addresses;
pub mod proxy_header;
pub mod secrets;
pub mod server_phase;
pub mod timestamps;

pub const VERSION: &str = match option_env!("EGGMAIL_BUILD_VERSION") {
    Some(version) if !version.is_empty() => version,
    _ => env!("CARGO_PKG_VERSION"),
};

pub use abort::{AbortSignal, AbortSwitch};
pub use clock::{Clock, SystemClock};
pub use connection_limits::{ConnectionLimits, ConnectionPermit};
pub use email_address::{EmailAddress, InvalidEmailAddress};
pub use futures::BoxFuture;
pub use https::{HttpsClient, HttpsUrl};
pub use in_flight::InFlight;
pub use ip_network::{InvalidIpNetwork, IpNetwork};
pub use jitter::Jitter;
pub use log::{LogLevel, MtaLog, NullLog};
pub use memory::{MemoryBudget, MemoryReservation, MemoryShare};
pub use message_trace::MessageTracer;
pub use secrets::{SecretError, SecretProtector, SecretPurpose};
pub use server_phase::ServerPhase;
