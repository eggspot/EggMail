use super::{first_day_of, name_of};

#[test]
fn a_partition_is_named_after_its_utc_day() {
    assert_eq!(name_of("message_event", 20_738), "message_event_p20261012");
    assert_eq!(name_of("message_index", 0), "message_index_p19700101");
}

#[test]
fn the_first_day_is_read_from_the_bound_the_server_prints() {
    for (bound, day) in [
        ("FOR VALUES FROM ('20738') TO ('20739')", Some(20_738)),
        ("FOR VALUES FROM (20738) TO (20739)", Some(20_738)),
        ("FOR VALUES FROM (MINVALUE) TO ('5')", None),
        ("DEFAULT", None),
    ] {
        assert_eq!(first_day_of(bound), day, "{bound}");
    }
}
