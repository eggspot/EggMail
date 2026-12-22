#[expect(dead_code, unused_imports, reason = "shared with the behaviour tests, which use all of it")]
#[path = "../suite/rig.rs"]
mod rig;

use std::sync::Arc;

use eggmail_core::SystemClock;
use eggmail_core::metrics::{Counter, Histogram};
use eggmail_delivery::QueueSampler;
use eggmail_delivery::metrics::{
    ATTEMPTS, BOUNCES_GENERATED, CLAIM_DURATION, CLAIMED, DKIM_KEY_FAILURES, GROUP_DURATION, HELD,
    QUEUE_SAMPLE_FAILURES, RECORD_DURATION,
};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::MessageEventType;
use eggmail_testkit::RecordedLog;

use crate::rig::{
    BreakableTable, RECIPIENT, RepairableSecrets, Rig, RigOptions, add_signing_key, domain, eventually,
    open_storage_in,
};

fn count_of(counter: &Counter, labels: &[&str]) -> u64 {
    let series = counter.series().into_iter().filter(|series| series.label_values == labels);
    series.map(|series| series.value).sum()
}

fn records_of(histogram: &Histogram, labels: &[&str]) -> u64 {
    let series = histogram.series().into_iter().filter(|series| series.label_values == labels);
    series.map(|series| series.value.total()).sum()
}

#[tokio::test]
async fn deliveries_are_counted_from_the_claim_to_the_stored_result() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.route_bounces_to_the_remote();
    rig.remote.answer_recipients(|recipient| {
        recipient.starts_with("gone@").then(|| Reply::new(550, Some("5.1.1"), "no such user"))
    });
    let message_id = rig.send_to(&[RECIPIENT, "gone@dest.example"]).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    eventually("the bounce is sent", async || rig.remote.messages().len() == 2).await;
    eventually("finished", async || rig.engine.pending_groups() == 0).await;
    assert_eq!(count_of(&CLAIMED, &[]), 3);
    assert_eq!(count_of(&ATTEMPTS, &["delivered"]), 2);
    assert_eq!(count_of(&ATTEMPTS, &["failed"]), 1);
    assert_eq!(count_of(&BOUNCES_GENERATED, &[]), 1);
    assert_eq!(records_of(&CLAIM_DURATION, &["claimed"]), 2);
    assert_eq!(records_of(&GROUP_DURATION, &[]), 2);
    assert_eq!(records_of(&RECORD_DURATION, &[]), 2);
    assert_eq!((count_of(&HELD, &[]), count_of(&DKIM_KEY_FAILURES, &[])), (0, 0));

    let secrets = Arc::new(RepairableSecrets::default());
    let rig = Rig::prepare(RigOptions { secrets, ..RigOptions::default() }).await;
    add_signing_key(rig.config(), &domain("example.org")).await;
    rig.start_engine();
    rig.send_to(&[RECIPIENT]).await;
    rig.until_held().await;
    assert_eq!((count_of(&HELD, &[]), count_of(&DKIM_KEY_FAILURES, &[])), (1, 1));

    let directory = tempfile::tempdir().expect("a directory");
    let storage = Arc::new(open_storage_in(directory.path()).await);
    let sampler = QueueSampler::new(storage, Arc::new(SystemClock), Arc::new(RecordedLog::default()));
    sampler.sample_once().await;
    assert_eq!(count_of(&QUEUE_SAMPLE_FAILURES, &[]), 0);
    BreakableTable::of(directory.path(), "queue.db", "delivery_queue").hide();
    sampler.sample_once().await;
    assert_eq!(count_of(&QUEUE_SAMPLE_FAILURES, &[]), 1);
}
