use time::macros::datetime;
use uuid::Uuid;

use super::{ExpiringRow, MAX_BATCH_BYTES, within_byte_budget};

fn rows(sizes: &[i64]) -> Vec<ExpiringRow> {
    sizes
        .iter()
        .map(|size| ExpiringRow { id: Uuid::nil(), received_at: datetime!(2026-10-12 12:30 UTC), size: *size })
        .collect()
}

#[test]
fn one_batch_of_deletes_stays_within_its_bytes_and_always_moves_on() {
    let half = MAX_BATCH_BYTES / 2;
    for (sizes, expected) in [
        ([].as_slice(), 0),
        (&[1, 2, 3], 3),
        (&[half, half, 1], 2),
        (&[half, half + 1, 1], 1),
        (&[MAX_BATCH_BYTES + 1, 1], 1),
    ] {
        assert_eq!(within_byte_budget(&rows(sizes)).len(), expected, "{sizes:?}");
    }
}
