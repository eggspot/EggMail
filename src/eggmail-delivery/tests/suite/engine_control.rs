use std::time::Duration;

use eggmail_delivery::{DeliveryEngine, DeliveryOptions};
use eggmail_storage::records::{ClaimedDelivery, MessageEventType, Tenant};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::rig::{DAY, Mail, RECIPIENT, Rig, RigOptions, TENANT, eventually};

const SHORT: Duration = Duration::from_millis(100);
const SECOND_TENANT: Uuid = Uuid::from_u128(0xa000_0000_0000_7000_8000_0000_0000_0002);

fn tenant(id: Uuid, name: &str) -> Tenant {
    Tenant {
        id,
        name: name.to_owned(),
        slug: name.to_owned(),
        enabled: true,
        created_at: OffsetDateTime::now_utc(),
        store_attachments: false,
        external_id: None,
        quota_bytes: None,
        policy_json: None,
        sending_address_id: None,
    }
}

async fn quiesce(rig: &Rig) {
    rig.engine.quiesce(SHORT).await.expect("the leases are released");
}

async fn waiting_delivery(rig: &Rig) -> ClaimedDelivery {
    assert_eq!(rig.queue().await.leased, 0);
    let mut claimed = rig.claimable_in(DAY).await;
    assert_eq!(claimed.len(), 1);
    claimed.remove(0)
}

#[tokio::test]
async fn work_aborted_while_the_final_reply_is_awaited_goes_back_as_a_possible_duplicate() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.remote.message_gate().close();
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.remote.message_gate().reached().await;
    quiesce(&rig).await;
    rig.remote.message_gate().open();
    assert!(rig.has_event(message_id, MessageEventType::AbortedBySwitch).await);
    assert!(rig.has_event(message_id, MessageEventType::PossibleDuplicate).await);
    let delivery = waiting_delivery(&rig).await;
    assert!(delivery.possible_duplicate);
    assert_eq!(delivery.attempt, 0);
}

#[tokio::test]
async fn work_aborted_before_the_message_was_sent_goes_back_unchanged() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.remote.recipient_gate().close();
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.remote.recipient_gate().reached().await;
    quiesce(&rig).await;
    rig.remote.recipient_gate().open();
    assert!(rig.has_event(message_id, MessageEventType::AbortedBySwitch).await);
    assert!(!rig.has_event(message_id, MessageEventType::PossibleDuplicate).await);
    assert!(rig.remote.messages().is_empty());
    assert!(!waiting_delivery(&rig).await.possible_duplicate);
}

#[tokio::test]
async fn work_that_finishes_in_time_is_not_aborted() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.remote.message_gate().close();
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.remote.message_gate().reached().await;
    let (quiesced, ()) = tokio::join!(rig.engine.quiesce(Duration::from_secs(30)), async {
        tokio::time::sleep(SHORT).await;
        assert_eq!(rig.engine.pending_groups(), 1);
        rig.remote.message_gate().open();
    });
    quiesced.expect("the leases are released");
    assert_eq!(rig.engine.pending_groups(), 0);
    assert!(rig.has_event(message_id, MessageEventType::Delivered).await);
    assert_eq!(rig.waiting().await, 0);
}

#[tokio::test]
async fn nothing_is_sent_after_a_quiesce_until_the_engine_resumes() {
    let rig = Rig::start(RigOptions::default()).await;
    quiesce(&rig).await;
    assert!(rig.engine.is_paused());
    let message_id = rig.send_to(&[RECIPIENT]).await;
    tokio::time::sleep(2 * SHORT).await;
    assert!(rig.remote.messages().is_empty());
    rig.engine.resume();
    rig.event(message_id, MessageEventType::Delivered).await;
}

#[tokio::test]
async fn an_engine_that_aborted_work_delivers_it_after_it_resumes() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.remote.message_gate().close();
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.remote.message_gate().reached().await;
    quiesce(&rig).await;
    rig.remote.message_gate().open();
    rig.engine.resume();
    rig.event(message_id, MessageEventType::Delivered).await;
}

#[tokio::test]
async fn a_stopped_engine_gives_its_work_back_and_ends() {
    let rig = Rig::prepare(RigOptions::default()).await;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let engine = rig.engine.clone();
    let running = tokio::spawn(async move {
        engine
            .run(async {
                let _ = stopped.await;
            })
            .await;
    });
    rig.deliver_to(&[RECIPIENT]).await;
    stop.send(()).expect("a running engine");
    tokio::time::timeout(Duration::from_secs(30), running).await.expect("it ends in time").expect("it ends well");
    rig.send_to(&["late@dest.example"]).await;
    tokio::time::sleep(2 * SHORT).await;
    assert_eq!(rig.remote.messages().len(), 1);
    assert_eq!(rig.queue().await.queued, 1);
}

#[tokio::test]
async fn no_more_groups_are_claimed_than_may_run_at_once() {
    let mut options = RigOptions::default();
    options.delivery.max_concurrent_groups = 2;
    let rig = Rig::prepare(options).await;
    rig.remote.message_gate().close();
    for number in 0..5 {
        rig.send_to(&[&format!("rcpt{number}@dest.example")]).await;
    }

    rig.start_engine();
    eventually("two are running", async || rig.engine.pending_groups() == 2).await;
    tokio::time::sleep(2 * SHORT).await;
    let queue = rig.queue().await;
    assert_eq!((queue.leased, queue.queued), (2, 3));
    rig.remote.message_gate().open();
    eventually("all are delivered", async || rig.remote.messages().len() == 5).await;
}

#[tokio::test]
async fn a_tenant_whose_mail_hangs_leaves_places_for_the_others() {
    let mut options = RigOptions::default();
    options.delivery.max_concurrent_groups = 4;
    let rig = Rig::prepare(options).await;
    for (id, name) in [(TENANT, "first"), (SECOND_TENANT, "second")] {
        rig.config().upsert_tenant(&tenant(id, name)).await.expect("the tenant is saved");
    }

    rig.remote.message_gate().close();
    for number in 0..6 {
        rig.send_to(&[&format!("rcpt{number}@dest.example")]).await;
    }

    rig.start_engine();
    eventually("three are running", async || rig.engine.pending_groups() == 3).await;
    tokio::time::sleep(2 * SHORT).await;
    assert_eq!(rig.engine.pending_groups(), 3);
    rig.send(Mail { tenant_id: SECOND_TENANT, ..Mail::to(&["other@dest.example"]) }).await;
    eventually("the other tenant has a place", async || rig.engine.pending_groups() == 4).await;
    rig.remote.message_gate().open();
    eventually("all are delivered", async || rig.remote.messages().len() == 7).await;
}

#[tokio::test]
async fn a_delivery_that_takes_longer_than_its_lease_is_not_handed_out_again() {
    let mut options = RigOptions::default();
    options.delivery.lease = Duration::from_secs(3);
    let rig = Rig::start(options).await;
    rig.remote.message_gate().close();
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.remote.message_gate().reached().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(rig.engine.pending_groups(), 1);
    rig.remote.message_gate().open();
    rig.event(message_id, MessageEventType::Delivered).await;
    assert!(!rig.has_event(message_id, MessageEventType::PossibleDuplicate).await);
    assert_eq!(rig.remote.messages().len(), 1);
}

#[tokio::test]
async fn options_that_could_never_deliver_are_refused() {
    let rig = Rig::prepare(RigOptions::default()).await;
    let usual = DeliveryOptions::new("egg.test");
    let cases = [
        DeliveryOptions { owner: " ".to_owned(), ..usual.clone() },
        DeliveryOptions { max_concurrent_groups: 0, ..usual.clone() },
        DeliveryOptions { max_tenant_share_percent: 0, ..usual.clone() },
        DeliveryOptions { max_tenant_share_percent: 101, ..usual.clone() },
        DeliveryOptions { claim_batch_size: 0, ..usual.clone() },
        DeliveryOptions { max_recipients_per_transaction: 0, ..usual.clone() },
        DeliveryOptions { lease: Duration::ZERO, ..usual.clone() },
        DeliveryOptions { idle_poll: Duration::ZERO, ..usual.clone() },
    ];
    for options in cases {
        let description = format!("{options:?}");
        assert!(DeliveryEngine::new(rig.services.clone(), options).is_err(), "{description}");
    }

    assert!(DeliveryEngine::new(rig.services.clone(), usual).is_ok());
}
