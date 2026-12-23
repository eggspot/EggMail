use eggmail_core::metrics::{Counter, Gauge, Instrument};

pub static CONNECTIONS: Counter = Counter::new("mta.imap.connections", "{connection}", "Accepted IMAP connections");
pub static REFUSED_CONNECTIONS: Counter = Counter::new(
    "mta.imap.connections.refused",
    "{connection}",
    "IMAP connections refused because a connection limit was reached",
);
pub static TLS_FAILURES: Counter =
    Counter::new("mta.imap.tls.failures", "{handshake}", "Failed TLS handshakes of IMAP connections");
pub static AUTH_FAILURES: Counter =
    Counter::new("mta.imap.auth.failures", "{attempt}", "Failed IMAP sign-in attempts");
pub static COMMANDS: Counter = Counter::new("mta.imap.commands", "{command}", "IMAP commands processed");
pub static BAD_COMMANDS: Counter =
    Counter::new("mta.imap.commands.bad", "{command}", "IMAP commands that were not understood");
pub static SENT_MESSAGES: Counter =
    Counter::new("mta.imap.messages.sent", "{message}", "Message contents sent to IMAP clients");
pub static APPENDED_MESSAGES: Counter =
    Counter::new("mta.imap.messages.appended", "{message}", "Messages stored by IMAP clients");
pub static ACTIVE_SESSIONS: Gauge =
    Gauge::new("mta.imap.sessions.active", "{session}", "Open IMAP sessions of signed-in clients");

pub static INSTRUMENTS: [Instrument; 9] = [
    Instrument::Counter(&CONNECTIONS),
    Instrument::Counter(&REFUSED_CONNECTIONS),
    Instrument::Counter(&TLS_FAILURES),
    Instrument::Counter(&AUTH_FAILURES),
    Instrument::Counter(&COMMANDS),
    Instrument::Counter(&BAD_COMMANDS),
    Instrument::Counter(&SENT_MESSAGES),
    Instrument::Counter(&APPENDED_MESSAGES),
    Instrument::Gauge(&ACTIVE_SESSIONS),
];
