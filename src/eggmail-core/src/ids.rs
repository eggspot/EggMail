use time::{Date, OffsetDateTime};
use uuid::{NoContext, Timestamp, Uuid};

pub fn new_id() -> Uuid {
    Uuid::new_v7(Timestamp::now(NoContext))
}

pub fn new_id_at(timestamp: OffsetDateTime) -> Uuid {
    let seconds = u64::try_from(timestamp.unix_timestamp()).unwrap_or(0);
    Uuid::new_v7(Timestamp::from_unix(NoContext, seconds, timestamp.nanosecond()))
}

pub fn unix_milliseconds(id: Uuid) -> i64 {
    id.as_bytes()[..6].iter().fold(0, |value, byte| (value << 8) | i64::from(*byte))
}

pub fn timestamp(id: Uuid) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(unix_milliseconds(id)) * 1_000_000).ok()
}

pub fn day(id: Uuid) -> Option<Date> {
    timestamp(id).map(OffsetDateTime::date)
}

pub fn compact(id: Uuid) -> String {
    id.simple().to_string()
}

pub fn prefix64(id: Uuid) -> u64 {
    id.as_u64_pair().0
}
