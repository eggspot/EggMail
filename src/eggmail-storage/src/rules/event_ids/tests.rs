use time::macros::datetime;
use uuid::Uuid;

use super::next;
use crate::instants;

#[test]
fn event_ids_increase_even_within_one_millisecond() {
    let at = datetime!(2126-10-12 12:00 UTC);
    let ids: Vec<Uuid> = (0..10_000).map(|_| next(at)).collect();
    assert!(ids.is_sorted_by(|earlier, later| earlier < later));
    assert!(ids.iter().all(|id| id.get_version_num() == 7));
    assert!(eggmail_core::ids::unix_milliseconds(ids[0]) >= instants::to_milliseconds(at));
}
