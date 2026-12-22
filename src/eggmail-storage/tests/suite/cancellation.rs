use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use eggmail_core::ids;
use eggmail_storage::StorageErrorKind;
use eggmail_storage::records::{
    AcceptedMessage, CancelResult, CancelledDelivery, DeliveryOutcome, MessageEvent, MessageEventType, SwitchRole,
    SwitchStage, SwitchState, WebhookEventDraft,
};
use eggmail_storage::rules::cancel_plan::{CANCELLED, CANCELLED_WITH_UNKNOWN_OUTCOME};
use uuid::Uuid;

use crate::harness::{
    Claim, DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, draft, only, sorted, together,
};

const A: &str = "a@example.org";
const B: &str = "b@example.org";
const C: &str = "c@example.org";

async fn cancel(store: &TestStore, message_id: Uuid) -> CancelResult {
    store.queue.cancel(TENANT_A, message_id, None, store.now(), None).await.expect("the cancellation is answered")
}

async fn cancel_for(store: &TestStore, message_id: Uuid, recipients: &[&str]) -> CancelResult {
    let recipients: Vec<String> = recipients.iter().map(|recipient| (*recipient).to_owned()).collect();
    let result = store.queue.cancel(TENANT_A, message_id, Some(&recipients), store.now(), None).await;
    result.expect("the cancellation is answered")
}

async fn cancel_and_observe(store: &TestStore, message_id: Uuid) -> (CancelResult, Vec<CancelledDelivery>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observer = Arc::clone(&seen);
    let events = Arc::new(move |delivery: &CancelledDelivery| {
        observer.lock().expect("no observer panics").push(delivery.clone());
        None
    });
    let result = store.queue.cancel(TENANT_A, message_id, None, store.now(), Some(events)).await;
    let mut seen = std::mem::take(&mut *seen.lock().expect("no observer panics"));
    seen.sort_by(|first, second| first.recipient.cmp(&second.recipient));
    (result.expect("the cancellation is answered"), seen)
}

async fn events_of(store: &TestStore, message_id: Uuid, wanted: MessageEventType) -> Vec<MessageEvent> {
    store.events(message_id).await.into_iter().filter(|event| event.event_type == wanted).collect()
}

async fn assert_status(store: &TestStore, message_id: Uuid, expected: &str) {
    if store.is_full() {
        assert_eq!(store.status(message_id).await.as_deref(), Some(expected));
    }
}

fn small(store: &TestStore, recipients: &[&str]) -> AcceptedMessage {
    AcceptedMessage { raw: store.raw(128), ..store.message_to(recipients) }
}

on_every_store! {
    async fn cancelling_finishes_every_waiting_recipient(store) {
        let id = store.accept_to(&[B, A, C]).await.message_id;
        let result = cancel(&store, id).await;
        assert_eq!(result.cancelled, [A, B, C]);
        assert!(result.in_flight.is_empty() && result.not_waiting.is_empty());
        assert_eq!(store.raw_of(id).await, None);
        assert_eq!(store.queue_statistics().await, eggmail_storage::records::QueueStatistics::default());
        assert!(store.claim_at(START + 2 * DAY).await.is_empty());
        assert_status(&store, id, "cancelled").await;
        if store.is_full() {
            let events = events_of(&store, id, MessageEventType::Cancelled).await;
            assert!(events.iter().all(|event| event.delivery_id.is_some()));
            assert_eq!(sorted(events.into_iter().filter_map(|event| event.recipient)), [A, B, C]);
        } else {
            assert_eq!(store.detail(id).await, None);
        }
    }

    async fn cancelling_one_recipient_leaves_the_others_deliverable(store) {
        let id = store.accept_to(&[A, B, C]).await.message_id;
        assert_eq!(cancel_for(&store, id, &[B]).await.cancelled, [B]);
        assert!(store.raw_of(id).await.is_some());
        let claimed = store.claim().await;
        assert_eq!(sorted(claimed.iter().map(|delivery| delivery.recipient.as_str())), [A, C]);
        assert_status(&store, id, "queued").await;
        for delivery in &claimed {
            store.record(delivery, DeliveryOutcome::Delivered).await;
        }

        assert_eq!(store.raw_of(id).await, None);
        assert_status(&store, id, "partial").await;
    }

    async fn a_leased_recipient_is_in_flight_and_left_alone(store) {
        let id = store.accept_to(&[A, B]).await.message_id;
        let leased = only(store.claim_with(Claim { max: 1, lease: 5 * MINUTE, ..Claim::default() }).await);
        let other = if leased.recipient.as_str() == A { B } else { A };
        let result = cancel(&store, id).await;
        assert_eq!(result.cancelled, [other]);
        assert_eq!(result.in_flight, [leased.recipient.as_str()]);
        assert!(store.raw_of(id).await.is_some());
        store.record(&leased, DeliveryOutcome::Delivered).await;
        assert_eq!(store.raw_of(id).await, None);
        assert!(store.claim_at(START + 2 * DAY).await.is_empty());
        assert_status(&store, id, "partial").await;
    }

    async fn a_cancel_that_finds_only_leased_recipients_changes_nothing(store) {
        let id = store.accept_to(&[A]).await.message_id;
        let delivery = store.claim_one().await;
        let result = cancel(&store, id).await;
        assert!(result.cancelled.is_empty());
        assert_eq!(result.in_flight, [A]);
        store.record(&delivery, DeliveryOutcome::Delivered).await;
        assert_status(&store, id, "delivered").await;
        assert!(events_of(&store, id, MessageEventType::Cancelled).await.is_empty());
    }

    async fn a_late_report_cannot_bring_a_cancelled_delivery_back(store) {
        let id = store.accept_to(&[A, B]).await.message_id;
        let stale = only(store.claim_with(Claim { max: 1, ..Claim::default() }).await);
        store.clock.advance(2 * MINUTE);
        assert_eq!(cancel(&store, id).await.cancelled, [A, B]);
        assert_eq!(store.raw_of(id).await, None);
        store.defer(&stale, store.now() + HOUR).await;
        store.record(&stale, DeliveryOutcome::Delivered).await;
        assert!(store.claim_at(START + 2 * DAY).await.is_empty());
        assert_status(&store, id, "cancelled").await;
        let types = store.event_types(id).await;
        assert!(!types.contains(&MessageEventType::Delivered) && !types.contains(&MessageEventType::Deferred));
    }

    async fn a_delivery_whose_holder_never_reported_is_cancelled_as_possibly_sent(store) {
        let id = store.accept_to(&[A, B]).await.message_id;
        let claimed = only(store.claim_with(Claim { max: 1, ..Claim::default() }).await);
        store.clock.advance(2 * MINUTE);
        let (result, seen) = cancel_and_observe(&store, id).await;
        assert_eq!(result.cancelled, [A, B]);
        let doubts: Vec<(&str, bool)> =
            seen.iter().map(|delivery| (delivery.recipient.as_str(), delivery.possible_duplicate)).collect();
        let unknown = claimed.recipient.as_str();
        assert_eq!(doubts, [(A, unknown == A), (B, unknown == B)]);
        if store.is_full() {
            for event in events_of(&store, id, MessageEventType::Cancelled).await {
                let is_unknown = event.recipient.as_deref() == Some(unknown);
                let expected = if is_unknown { CANCELLED_WITH_UNKNOWN_OUTCOME } else { CANCELLED };
                assert_eq!(event.message.as_deref(), Some(expected));
            }

            let duplicate = only(events_of(&store, id, MessageEventType::PossibleDuplicate).await);
            assert_eq!(duplicate.recipient.as_deref(), Some(unknown));
        }
    }

    async fn a_released_expired_lease_keeps_the_doubt_and_a_graceful_release_does_not(store) {
        let doubtful = store.accept_to(&[A]).await.message_id;
        store.claim_one().await;
        store.clock.advance(2 * MINUTE);
        assert_eq!(store.queue.release_expired_leases(store.now()).await.expect("leases are released"), 1);
        assert_eq!(cancel(&store, doubtful).await.cancelled, [A]);

        let clean = store.accept_to(&[A]).await.message_id;
        store.claim_one().await;
        assert_eq!(store.queue.release_owned_leases("worker-1").await.expect("leases are released"), 1);
        assert_eq!(cancel(&store, clean).await.cancelled, [A]);
        if store.is_full() {
            for (id, duplicates, message) in [(doubtful, 1, CANCELLED_WITH_UNKNOWN_OUTCOME), (clean, 0, CANCELLED)] {
                assert_eq!(events_of(&store, id, MessageEventType::PossibleDuplicate).await.len(), duplicates);
                let cancelled = only(events_of(&store, id, MessageEventType::Cancelled).await);
                assert_eq!(cancelled.message.as_deref(), Some(message));
            }
        }
    }

    async fn a_deferred_recipient_can_be_cancelled(store) {
        let id = store.accept_to(&[A]).await.message_id;
        let delivery = store.claim_one().await;
        store.defer(&delivery, START + HOUR).await;
        assert_eq!(cancel(&store, id).await.cancelled, [A]);
        assert!(store.claim_at(START + 2 * DAY).await.is_empty());
        assert_status(&store, id, "cancelled").await;
    }

    async fn recipients_match_whatever_their_case_and_the_others_are_reported(store) {
        let id = store.accept_to(&[A, B]).await.message_id;
        let claimed = store.claim().await;
        let first = claimed.iter().find(|delivery| delivery.recipient.as_str() == A).expect("a delivery");
        store.record(first, DeliveryOutcome::Delivered).await;
        store.clock.advance(5 * MINUTE);
        let result = cancel_for(&store, id, &["B@Example.ORG", A, "stranger@example.org"]).await;
        assert_eq!(result.cancelled, [B]);
        assert!(result.in_flight.is_empty());
        assert_eq!(result.not_waiting, [A, "stranger@example.org"]);
        assert_status(&store, id, "partial").await;
    }

    async fn cancelling_twice_or_an_unknown_message_finds_nothing(store) {
        let id = store.accept_to(&[A]).await.message_id;
        assert_eq!(cancel(&store, id).await.cancelled, [A]);
        assert_eq!(cancel(&store, id).await, CancelResult::default());
        assert_eq!(cancel_for(&store, id, &[A]).await.not_waiting, [A]);
        assert_eq!(cancel(&store, ids::new_id_at(store.now())).await, CancelResult::default());
        if store.is_full() {
            assert_eq!(events_of(&store, id, MessageEventType::Cancelled).await.len(), 1);
        }
    }

    async fn a_message_of_another_tenant_cannot_be_cancelled(store) {
        let id = store.accept_to(&[A]).await.message_id;
        let requested = [A.to_owned()];
        for (recipients, not_waiting) in [(None, Vec::new()), (Some(&requested[..]), requested.to_vec())] {
            let result = store.queue.cancel(TENANT_B, id, recipients, store.now(), None).await;
            let expected = CancelResult { not_waiting, ..CancelResult::default() };
            assert_eq!(result.expect("the cancellation is answered"), expected);
        }

        assert_eq!(store.claim().await.len(), 1);
    }

    async fn cancelling_counts_nothing_and_names_no_detail(store) {
        let id = store.accept_to(&["a@one.example", "b@two.example"]).await.message_id;
        cancel(&store, id).await;
        let rows = store.hourly(Some(TENANT_A)).await;
        assert_eq!(rows.iter().map(|row| row.counts.total()).sum::<i64>(), 2);
        let events = store.recent_events(Some(TENANT_A), 10).await;
        let events: Vec<_> = events.iter().map(|event| (event.event_type.as_str(), &event.detail)).collect();
        assert_eq!(events, [("cancelled", &None), ("cancelled", &None)]);
    }

    async fn the_event_of_a_cancellation_goes_to_the_subscribed_endpoints(store) {
        let subscribed = store.add_endpoint(TENANT_A, true, &["message.cancelled"]).await;
        let to_everything = store.add_endpoint(TENANT_A, true, &["*"]).await;
        store.add_endpoint(TENANT_A, true, &["message.delivered"]).await;
        store.add_endpoint(TENANT_A, false, &["message.cancelled"]).await;
        store.add_endpoint(TENANT_B, true, &["message.cancelled"]).await;
        let id = store.accept_to(&[A, B]).await.message_id;
        let events = Arc::new(|delivery: &CancelledDelivery| {
            Some(WebhookEventDraft {
                payload_json: format!(r#"{{"recipient":"{}"}}"#, delivery.recipient),
                ..draft("message.cancelled")
            })
        });
        let recipients = [A.to_owned()];
        let result = store.queue.cancel(TENANT_A, id, Some(&recipients), store.now(), Some(events)).await;
        assert_eq!(result.expect("the cancellation is answered").cancelled, [A]);
        let items = store.claim_webhooks_at(START + HOUR).await;
        assert_eq!(sorted(items.iter().map(|item| item.endpoint_id)), sorted([subscribed, to_everything]));
        for item in &items {
            assert_eq!((item.tenant_id, item.event_type.as_str()), (TENANT_A, "message.cancelled"));
            assert_eq!(item.payload_json, r#"{"recipient":"a@example.org"}"#);
        }
    }

    async fn the_events_see_only_cancelled_deliveries_with_their_details(store) {
        let message = store.accept_to(&[A, B]).await;
        let held = only(store.claim_with(Claim { max: 1, lease: 5 * MINUTE, ..Claim::default() }).await);
        let (_, seen) = cancel_and_observe(&store, message.message_id).await;
        let waiting = message
            .recipients
            .iter()
            .find(|recipient| recipient.delivery_id != held.delivery_id)
            .expect("the other recipient");
        let expected = CancelledDelivery {
            delivery_id: waiting.delivery_id,
            message_id: message.message_id,
            tenant_id: TENANT_A,
            envelope_from: "sender@example.com".to_owned(),
            recipient: waiting.address.as_str().to_owned(),
            attempt: 0,
            possible_duplicate: false,
            at: START,
        };
        assert_eq!(seen, [expected]);
    }

    async fn waiting_counts_every_waiting_recipient_whatever_was_requested(store) {
        let id = store.accept_to(&[A, B, C]).await.message_id;
        let result = cancel_for(&store, id, &[A, "x@example.org"]).await;
        assert_eq!((result.waiting, result.not_waiting), (3, vec!["x@example.org".to_owned()]));
        assert_eq!(cancel(&store, id).await.waiting, 2);
        assert_eq!(cancel(&store, id).await.waiting, 0);
    }

    async fn a_delivery_held_by_a_backend_switch_is_reported_and_not_cancelled(store) {
        let id = store.accept_to(&[A]).await.message_id;
        let switch_id = Uuid::new_v4();
        assert_eq!(store.transfer.hold_queue(switch_id).await.expect("the queue is held"), 1);
        let result = cancel(&store, id).await;
        assert!(result.cancelled.is_empty() && result.in_flight.is_empty());
        assert_eq!(result.transfer_held, [A]);
        assert_eq!(store.transfer.count_held_rows(switch_id).await.expect("held rows are counted"), 1);
        store.transfer.release_queue(switch_id).await.expect("the queue is released");
        assert_eq!(cancel(&store, id).await.cancelled, [A]);
    }

    async fn a_fenced_store_refuses_to_cancel_and_changes_nothing(store) {
        let id = store.accept_to(&[A]).await.message_id;
        let fence = SwitchState {
            switch_id: Uuid::new_v4(),
            role: SwitchRole::Source,
            stage: SwitchStage::Fenced,
            updated_at: store.now(),
            detail: Some("test".to_owned()),
        };
        store.transfer.set_state(&fence).await.expect("the store is fenced");
        let refused = store.queue.cancel(TENANT_A, id, None, store.now(), None).await;
        assert_eq!(refused.expect_err("the store is fenced").kind(), StorageErrorKind::Fenced);
        store.transfer.clear_state().await.expect("the fence is removed");
        assert_eq!(cancel(&store, id).await.cancelled, [A]);
    }

    async fn cancelling_the_last_recipient_keeps_a_retained_raw_message(store) {
        let message = AcceptedMessage { retain_raw: true, ..store.message_to(&[A, B]) };
        let message = store.accept(message).await;
        let id = message.message_id;
        cancel_for(&store, id, &[A]).await;
        assert_eq!(store.retained(TENANT_A, id).await, None);
        cancel(&store, id).await;
        assert_eq!(store.raw_of(id).await, None);
        assert_eq!(store.retained(TENANT_A, id).await, store.is_full().then_some(message.raw));
    }

    async fn racing_claims_and_cancels_never_touch_the_same_delivery(store) {
        const MESSAGES: usize = 40;
        let mut messages = Vec::new();
        for number in 0..MESSAGES {
            let recipient = format!("r{number}@example.org");
            messages.push(store.accept(small(&store, &[recipient.as_str()])).await);
        }

        let results: Mutex<Vec<(Uuid, CancelResult)>> = Mutex::new(Vec::new());
        let answered = || results.lock().expect("no worker panics").len();
        let claimer = async |owner: &str| {
            let mut claimed = Vec::new();
            loop {
                let batch = store.claim_with(Claim { owner, max: 3, lease: HOUR, ..Claim::default() }).await;
                if batch.is_empty() && answered() == MESSAGES {
                    return claimed;
                }

                claimed.extend(batch.into_iter().map(|delivery| delivery.delivery_id));
                tokio::task::yield_now().await;
            }
        };
        let canceller = async {
            for message in &messages {
                let result = cancel(&store, message.message_id).await;
                results.lock().expect("no worker panics").push((message.recipients[0].delivery_id, result));
                tokio::task::yield_now().await;
            }
        };
        let (first, second, third, ()) = tokio::join!(claimer("w0"), claimer("w1"), claimer("w2"), canceller);
        let claimed: Vec<Uuid> = [first, second, third].concat();
        let distinct: BTreeSet<Uuid> = claimed.iter().copied().collect();
        assert_eq!(claimed.len(), distinct.len());
        let results = results.into_inner().expect("no worker panics");
        for (delivery_id, result) in &results {
            assert_eq!(result.cancelled.len() + result.in_flight.len(), 1);
            assert_eq!(distinct.contains(delivery_id), result.cancelled.is_empty());
        }

        assert_eq!(results.len(), MESSAGES);
    }

    async fn a_cancel_racing_a_deferral_ends_in_one_consistent_state(store) {
        let mut work = Vec::new();
        for number in 0..30 {
            let recipient = format!("r{number}@example.org");
            let message = store.accept(small(&store, &[recipient.as_str()])).await;
            let claimed = only(store.claim_with(Claim { max: 1, lease: HOUR, ..Claim::default() }).await);
            work.push((message.message_id, claimed));
        }

        let results = together(work.iter().map(|(message_id, claimed)| async {
            let (result, ()) = tokio::join!(cancel(&store, *message_id), store.defer(claimed, START + HOUR));
            (*message_id, result)
        }))
        .await;
        let mut survivors = 0;
        for (message_id, result) in results {
            let is_cancelled = result.cancelled.len() == 1;
            assert_eq!(is_cancelled, result.in_flight.is_empty());
            survivors += usize::from(!is_cancelled);
            assert_status(&store, message_id, if is_cancelled { "cancelled" } else { "deferred" }).await;
            if store.is_full() {
                let cancelled = events_of(&store, message_id, MessageEventType::Cancelled).await.len();
                assert_eq!(cancelled, usize::from(is_cancelled));
                assert_eq!(events_of(&store, message_id, MessageEventType::Deferred).await.len(), 1);
            }
        }

        assert_eq!(store.claim_at(START + 2 * DAY).await.len(), survivors);
    }

    async fn concurrent_cancels_cancel_each_recipient_once(store) {
        let recipients: Vec<String> = (0..12).map(|number| format!("r{number}@example.org")).collect();
        let recipients: Vec<&str> = recipients.iter().map(String::as_str).collect();
        let id = store.accept_to(&recipients).await.message_id;
        let results = together((0..3).map(|_| cancel(&store, id))).await;
        let cancelled = sorted(results.into_iter().flat_map(|result| result.cancelled));
        assert_eq!(cancelled, sorted(recipients));
        assert_eq!(store.raw_of(id).await, None);
        assert!(store.claim_at(START + 2 * DAY).await.is_empty());
        assert_status(&store, id, "cancelled").await;
        if store.is_full() {
            assert_eq!(events_of(&store, id, MessageEventType::Cancelled).await.len(), 12);
        }
    }
}

on_full_stores! {
    async fn a_bounce_wins_over_a_cancellation(store) {
        let id = store.accept_to(&[A, B, C]).await.message_id;
        let claimed = store.claim().await;
        store.record(&claimed[0], DeliveryOutcome::Failed).await;
        store.clock.advance(2 * MINUTE);
        assert_eq!(cancel(&store, id).await.cancelled.len(), 2);
        assert_eq!(store.status(id).await.as_deref(), Some("bounced"));
    }
}
