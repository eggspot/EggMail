use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{Clock, LogLevel};
use eggmail_delivery::{QueueReading, QueueSampler};
use eggmail_testkit::{ManualClock, RecordedLog};
use time::OffsetDateTime;

use crate::rig::{BreakableTable, MINUTE, RECIPIENT, Rig, RigOptions, eventually, open_storage_in};

struct Sampling {
    rig: Rig,
    clock: Arc<ManualClock>,
    log: Arc<RecordedLog>,
    sampler: Arc<QueueSampler>,
}

impl Sampling {
    async fn of(rig: Rig) -> Self {
        let clock = Arc::new(ManualClock::starting_at(OffsetDateTime::now_utc()));
        let log = Arc::new(RecordedLog::default());
        let storage = Arc::clone(&rig.services.storage);
        let sampler = Arc::new(QueueSampler::new(storage, clock.clone(), log.clone()));
        Self { rig, clock, log, sampler }
    }

    fn reading(&self) -> QueueReading {
        self.sampler.reading().expect("a sample")
    }
}

#[tokio::test]
async fn a_reading_is_the_last_sample_with_ages_up_to_now() {
    let sampling = Sampling::of(Rig::prepare(RigOptions::default()).await).await;
    sampling.rig.send_to(&["a@dest.example", "b@dest.example"]).await;
    sampling.rig.send_to(&["c@dest.example"]).await;
    assert_eq!(sampling.sampler.reading(), None);

    sampling.sampler.sample_once().await;
    sampling.rig.send_to(&["later@dest.example"]).await;
    sampling.clock.advance(10 * MINUTE);
    let reading = sampling.reading();
    assert_eq!((reading.queued, reading.deferred, reading.leased), (3, 0, 0));
    assert!(reading.spool_bytes > 0);
    assert_eq!(reading.sample_age, 10 * MINUTE);
    let age = reading.oldest_due_age;
    assert!((9 * MINUTE..11 * MINUTE).contains(&age), "{age:?}");
}

#[tokio::test]
async fn an_empty_queue_reads_as_zeros() {
    let sampling = Sampling::of(Rig::prepare(RigOptions::default()).await).await;
    sampling.sampler.sample_once().await;
    let expected = QueueReading {
        queued: 0,
        deferred: 0,
        leased: 0,
        oldest_due_age: Duration::ZERO,
        spool_bytes: 0,
        sample_age: sampling.reading().sample_age,
    };
    assert_eq!(sampling.reading(), expected);
}

#[tokio::test]
async fn mail_that_is_due_later_is_not_overdue() {
    let sampling = Sampling::of(Rig::prepare(RigOptions::default()).await).await;
    sampling.rig.send_to(&[RECIPIENT]).await;
    sampling.sampler.sample_once().await;
    sampling.clock.set_wall_clock(sampling.clock.now() - MINUTE);
    assert_eq!(sampling.reading().oldest_due_age, Duration::ZERO);
}

#[tokio::test]
async fn sampling_goes_on_through_a_failure_that_is_logged_once_and_keeps_the_last_numbers() {
    let directory = tempfile::tempdir().expect("a directory");
    let storage = Some(open_storage_in(directory.path()).await);
    let sampling = Sampling::of(Rig::prepare(RigOptions { storage, ..RigOptions::default() }).await).await;
    let queue = BreakableTable::of(directory.path(), "queue.db", "delivery_queue");
    sampling.rig.send_to(&[RECIPIENT]).await;
    sampling.sampler.sample_once().await;

    queue.hide();
    sampling.sampler.sample_once().await;
    sampling.sampler.sample_once().await;
    assert_eq!(sampling.reading().queued, 1);
    let warnings = sampling.log.at(LogLevel::Warning);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].message.contains("the gauges keep their last values"));
    assert!(warnings[0].error.is_some());

    let sampler = Arc::clone(&sampling.sampler);
    let running = tokio::spawn(async move { sampler.run(Duration::from_millis(20)).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!running.is_finished());
    queue.restore();
    sampling.rig.send_to(&["second@dest.example"]).await;
    eventually("sampled again", async || sampling.reading().queued == 2).await;
    running.abort();
}
