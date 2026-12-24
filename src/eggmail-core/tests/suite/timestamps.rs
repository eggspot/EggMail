use eggmail_core::timestamps::iso_milliseconds;
use time::macros::datetime;

#[test]
fn a_time_is_written_in_utc_with_milliseconds() {
    assert_eq!(iso_milliseconds(datetime!(2026-10-14 12:00 UTC)), "2026-10-14T12:00:00.000Z");
    assert_eq!(iso_milliseconds(datetime!(2026-01-02 03:04:05.678_9 +7)), "2026-01-01T20:04:05.678Z");
}
