use std::time::Duration;

use time::OffsetDateTime;
use uuid::Uuid;

const MILLISECONDS_PER_DAY: i64 = 86_400_000;
const MILLISECONDS_PER_HOUR: i64 = 3_600_000;

pub const EPOCH: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

pub fn to_milliseconds(instant: OffsetDateTime) -> i64 {
    i64::try_from(instant.unix_timestamp_nanos().div_euclid(1_000_000)).unwrap_or(i64::MAX)
}

pub fn from_milliseconds(milliseconds: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(milliseconds) * 1_000_000).unwrap_or(EPOCH)
}

pub fn normalize(instant: OffsetDateTime) -> OffsetDateTime {
    from_milliseconds(to_milliseconds(instant))
}

pub fn day_number(instant: OffsetDateTime) -> i64 {
    to_milliseconds(instant).div_euclid(MILLISECONDS_PER_DAY)
}

pub fn day_of(message_id: Uuid) -> i64 {
    eggmail_core::ids::unix_milliseconds(message_id) / MILLISECONDS_PER_DAY
}

pub fn day_start(day: i64) -> OffsetDateTime {
    from_milliseconds(day * MILLISECONDS_PER_DAY)
}

pub fn hour_start(instant: OffsetDateTime) -> OffsetDateTime {
    let milliseconds = to_milliseconds(instant);
    from_milliseconds(milliseconds - milliseconds.rem_euclid(MILLISECONDS_PER_HOUR))
}

pub fn days_before(instant: OffsetDateTime, days: u32) -> OffsetDateTime {
    instant - Duration::from_secs(u64::from(days) * 24 * 60 * 60)
}
