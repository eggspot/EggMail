use eggmail_core::metrics::{Counter, Gauge, Histogram, Instrument};

pub static CONNECTIONS: Counter =
    Counter::new("mta.smtp.server.connections", "{connection}", "Accepted connections");
pub static REFUSED_CONNECTIONS: Counter = Counter::new(
    "mta.smtp.server.connections.refused",
    "{connection}",
    "Connections refused by limits or policy",
);
pub static MESSAGES: Counter = Counter::new("mta.smtp.server.messages", "{message}", "Messages accepted (250)");
pub static REJECTED_MESSAGES: Counter =
    Counter::new("mta.smtp.server.messages.rejected", "{message}", "Messages refused after DATA");
pub static BYTES: Counter = Counter::new("mta.smtp.server.bytes", "By", "Message bytes accepted");
pub static COMMANDS: Counter = Counter::new("mta.smtp.server.commands", "{command}", "Commands processed");
pub static PROTOCOL_ERRORS: Counter = Counter::new(
    "mta.smtp.server.protocol_errors",
    "{error}",
    "Protocol violations (bad syntax/sequence, smuggling attempts)",
);
pub static TLS_HANDSHAKES: Counter =
    Counter::new("mta.smtp.server.tls.handshakes", "{handshake}", "Completed TLS handshakes");
pub static TLS_FAILURES: Counter =
    Counter::new("mta.smtp.server.tls.failures", "{handshake}", "Failed TLS handshakes");
pub static AUTH_FAILURES: Counter =
    Counter::new("mta.smtp.server.auth.failures", "{attempt}", "Failed AUTH attempts");
pub static TRANSACTION_DURATION: Histogram = Histogram::of_seconds(
    "mta.smtp.server.transaction.duration",
    "Time from end of DATA to final reply",
    &[],
);
pub static ACTIVE_SESSIONS: Gauge = Gauge::new("mta.smtp.server.sessions.active", "{session}", "Open sessions");

pub static INSTRUMENTS: [Instrument; 12] = [
    Instrument::Counter(&CONNECTIONS),
    Instrument::Counter(&REFUSED_CONNECTIONS),
    Instrument::Counter(&MESSAGES),
    Instrument::Counter(&REJECTED_MESSAGES),
    Instrument::Counter(&BYTES),
    Instrument::Counter(&COMMANDS),
    Instrument::Counter(&PROTOCOL_ERRORS),
    Instrument::Counter(&TLS_HANDSHAKES),
    Instrument::Counter(&TLS_FAILURES),
    Instrument::Counter(&AUTH_FAILURES),
    Instrument::Histogram(&TRANSACTION_DURATION),
    Instrument::Gauge(&ACTIVE_SESSIONS),
];
