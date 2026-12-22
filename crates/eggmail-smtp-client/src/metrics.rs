use eggmail_core::metrics::{Counter, Instrument};

pub static CONNECTIONS: Counter =
    Counter::new("mta.smtp.client.connections", "{connection}", "Outbound connections established");
pub static TLS_HANDSHAKES: Counter =
    Counter::new("mta.smtp.client.tls.handshakes", "{handshake}", "Completed outbound TLS handshakes");
pub static TLS_FAILURES: Counter =
    Counter::new("mta.smtp.client.tls.failures", "{handshake}", "Failed outbound TLS handshakes");
pub static POOL_HITS: Counter =
    Counter::new("mta.smtp.client.pool.hits", "{connection}", "Connections reused from the pool");

pub static INSTRUMENTS: [Instrument; 4] = [
    Instrument::Counter(&CONNECTIONS),
    Instrument::Counter(&TLS_HANDSHAKES),
    Instrument::Counter(&TLS_FAILURES),
    Instrument::Counter(&POOL_HITS),
];
