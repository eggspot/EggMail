use std::sync::Arc;

use eggmail_core::ids;
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{CancelResult, MessageEventType};
use eggmail_storage::rules::cancel_plan::CancelEvents;
use eggmail_webhooks::events;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::events_and_logs::add_endpoint;
use crate::rig::{DAY, MINUTE, RECIPIENT, Rig, RigOptions, TENANT, eventually};

async fn cancel(rig: &Rig, message_id: Uuid, recipients: Option<&[&str]>) -> CancelResult {
    let recipients: Option<Vec<_>> =
        recipients.map(|recipients| recipients.iter().map(|recipient| (*recipient).to_owned()).collect());
    let now = OffsetDateTime::now_utc();
    let cancelled = rig.storage().queue.cancel(TENANT, message_id, recipients.as_deref(), now, None).await;
    cancelled.expect("the queue is writable")
}

async fn status_of(rig: &Rig, message_id: Uuid) -> String {
    let message = rig.storage().history.message(TENANT, message_id).await.expect("the history is readable");
    message.expect("a known message").summary.status
}

#[tokio::test]
async fn a_message_cancelled_before_its_first_attempt_is_never_sent() {
    let rig = Rig::prepare(RigOptions::default()).await;
    let message_id = rig.send_to(&["gone@dest.example", "also@dest.example"]).await;
    let mut result = cancel(&rig, message_id, None).await;
    result.cancelled.sort();
    assert_eq!(result.cancelled, ["also@dest.example", "gone@dest.example"]);

    rig.start_engine();
    rig.deliver_to(&["after@dest.example"]).await;
    assert_eq!(rig.remote.only_message().recipients, ["after@dest.example"]);
    let events = rig.events(message_id).await;
    let cancelled = events.iter().filter(|event| event.event_type == MessageEventType::Cancelled);
    assert_eq!(cancelled.count(), 2);
    for event_type in [MessageEventType::Delivered, MessageEventType::Deferred, MessageEventType::Bounced] {
        assert!(events.iter().all(|event| event.event_type != event_type));
    }
}

#[tokio::test]
async fn a_deferred_message_that_is_cancelled_is_not_tried_again() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.remote.refuse_messages_with(Reply::new(451, Some("4.7.1"), "Greylisted, try again later"));
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.event(message_id, MessageEventType::Deferred).await;
    rig.remote.take_messages();
    eventually("deferred", async || rig.queue().await.deferred == 1).await;
    assert_eq!(cancel(&rig, message_id, None).await.cancelled, [RECIPIENT]);
    assert_eq!(rig.waiting().await, 0);
    assert!(rig.claimable_in(2 * DAY).await.is_empty());
    assert!(rig.remote.messages().is_empty());
    assert_eq!(status_of(&rig, message_id).await, "cancelled");
}

#[tokio::test]
async fn a_delivery_in_the_middle_of_its_transaction_is_not_cancelled() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.remote.message_gate().close();
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.remote.message_gate().reached().await;
    let result = cancel(&rig, message_id, None).await;
    assert!(result.cancelled.is_empty());
    assert_eq!(result.in_flight, [RECIPIENT]);

    rig.remote.message_gate().open();
    rig.event(message_id, MessageEventType::Delivered).await;
    assert!(!rig.has_event(message_id, MessageEventType::Cancelled).await);
    assert_eq!(status_of(&rig, message_id).await, "delivered");
    assert_eq!(rig.remote.messages().len(), 1);
    eventually("the queue is empty", async || rig.waiting().await == 0).await;
    let result = cancel(&rig, message_id, Some(&[RECIPIENT])).await;
    assert!(result.cancelled.is_empty());
    assert_eq!(result.not_waiting, [RECIPIENT]);
}

#[tokio::test]
async fn cancelling_one_recipient_still_delivers_to_the_others() {
    let rig = Rig::prepare(RigOptions::default()).await;
    let message_id = rig.send_to(&["keep@dest.example", "drop@dest.example"]).await;
    cancel(&rig, message_id, Some(&["drop@dest.example"])).await;
    rig.start_engine();
    rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(rig.remote.only_message().recipients, ["keep@dest.example"]);
    assert_eq!(status_of(&rig, message_id).await, "partial");
}

#[tokio::test]
async fn a_cancelled_message_publishes_its_own_event_and_nothing_else() {
    let rig = Rig::prepare(RigOptions::default()).await;
    let endpoint_id = add_endpoint(&rig, events::CANCELLED).await;
    let message_id = rig.send_to(&["gone@dest.example"]).await;
    let now = OffsetDateTime::now_utc();
    let event_of: CancelEvents = Arc::new(|cancelled| Some(events::for_cancelled(cancelled)));
    let result = rig.storage().queue.cancel(TENANT, message_id, None, now, Some(event_of)).await;
    assert_eq!(result.expect("the queue is writable").cancelled, ["gone@dest.example"]);

    rig.start_engine();
    rig.deliver_to(&["after@dest.example"]).await;
    let due = OffsetDateTime::now_utc() + MINUTE;
    let queued = rig.storage().webhooks.claim("test", 10, due, MINUTE).await.expect("the outbox is readable");
    assert_eq!(queued.len(), 1);
    assert_eq!((queued[0].event_type.as_str(), queued[0].endpoint_id), (events::CANCELLED, endpoint_id));
    assert!(queued[0].payload_json.contains(&ids::compact(message_id)));
    assert_eq!(rig.remote.only_message().recipients, ["after@dest.example"]);
}
