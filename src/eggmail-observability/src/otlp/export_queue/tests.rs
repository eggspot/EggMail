use std::time::Duration;

use super::{BATCH_SIZE, CAPACITY, ExportQueue};
use crate::metrics::DROPPED;

#[tokio::test]
async fn a_full_batch_is_announced_and_items_beyond_the_capacity_are_dropped_and_counted() {
    let queue = ExportQueue::new("queue-test");
    assert!(queue.take_batch().is_none());
    for number in 1..BATCH_SIZE {
        queue.add(number);
    }

    let announced = tokio::time::timeout(Duration::from_millis(50), queue.has_full_batch()).await;
    assert!(announced.is_err());
    for number in BATCH_SIZE..=CAPACITY + 3 {
        queue.add(number);
    }

    queue.has_full_batch().await;
    let batches: Vec<_> = std::iter::from_fn(|| queue.take_batch()).collect();
    assert!(batches.iter().all(|batch| batch.len() == BATCH_SIZE));
    assert_eq!(batches.concat(), (1..=CAPACITY).collect::<Vec<_>>());
    let dropped = DROPPED.series();
    let dropped = dropped.iter().find(|series| series.label_values == ["queue-test"]);
    assert_eq!(dropped.expect("a series").value, 3);
}
