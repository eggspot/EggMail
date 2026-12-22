use std::time::Duration;

use time::OffsetDateTime;

use super::stored_enum;

stored_enum!(PeerSignalKind {
    CircuitOpened = 0 => "circuit_opened",
    DestinationSlowedDown = 1 => "destination_slowed_down",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSignal {
    pub kind: PeerSignalKind,
    pub key: String,
    pub valid_for: Duration,
    pub cooldown: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReceivedPeerSignal {
    pub replica_name: String,
    pub signal: PeerSignal,
    pub raised_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthFailureCount {
    pub key_digest: String,
    pub bucket: i64,
    pub count: i64,
}
