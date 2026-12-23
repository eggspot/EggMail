use std::collections::HashSet;

use eggmail_core::ids;
use time::macros::{date, datetime};
use uuid::Uuid;

#[test]
fn an_id_carries_the_time_it_was_made_at() {
    let time = datetime!(2026-10-12 08:00:00.123 UTC);
    let id = ids::new_id_at(time);
    assert_eq!(id.get_version_num(), 7);
    assert_eq!(ids::timestamp(id), Some(time));
    assert_eq!(ids::day(id), Some(date!(2026 - 10 - 12)));
}

#[test]
fn ids_made_at_the_same_moment_are_distinct_and_differ_in_their_first_half() {
    let made: HashSet<Uuid> = (0..10_000).map(|_| ids::new_id()).collect();
    assert_eq!(made.len(), 10_000);
    let first_halves: HashSet<u64> = made.into_iter().map(ids::prefix64).collect();
    assert!(first_halves.len() > 1_000, "{} first halves", first_halves.len());
}

#[test]
fn a_later_time_gives_a_later_id() {
    let earlier = ids::new_id_at(datetime!(2026-10-12 08:00:00 UTC));
    let later = ids::new_id_at(datetime!(2026-10-12 08:00:00.001 UTC));
    assert!(earlier < later);
}

#[test]
fn the_compact_form_is_32_hexadecimal_digits_that_parse_back() {
    let id = ids::new_id();
    let compact = ids::compact(id);
    assert_eq!(compact.len(), 32);
    assert_eq!(Uuid::try_parse(&compact), Ok(id));
}
