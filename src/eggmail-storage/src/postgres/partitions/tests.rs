use super::{DayPartition, day_partition, name_of};

#[test]
fn a_partition_is_named_after_its_utc_day() {
    assert_eq!(name_of("message_event", 20_738), "message_event_p20261012");
    assert_eq!(name_of("message_index", 0), "message_index_p19700101");
}

#[test]
fn the_name_of_a_partition_tells_its_table_and_day() {
    let name = "message_raw_retained_p20261012".to_owned();
    let table = "message_raw_retained".to_owned();
    let expected = DayPartition { table, name: name.clone(), day: 20_738, is_detach_pending: true };
    assert_eq!(day_partition(name, true), Some(expected));
    for other in ["message_event_default", "message_event_p2026", "message_event_p20261399", "message_event"] {
        assert_eq!(day_partition(other.to_owned(), false), None, "{other}");
    }
}
