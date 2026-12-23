use std::collections::BTreeSet;

use eggmail_core::ids;
use eggmail_storage::records::{
    AcceptedMessage, DeliveryAttempt, DeliveryOutcome, MessageEventType, StatCounter, Suppression, SuppressionReason,
    WebhookEventDraft,
};
use uuid::Uuid;

use crate::harness::{
    Claim, DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, address, count, draft, only, sorted, together,
};

const SECOND: std::time::Duration = std::time::Duration::from_secs(1);

async fn is_suppressed(store: &TestStore, tenant_id: Uuid, address: &str) -> bool {
    store.config.is_suppressed(tenant_id, address).await.expect("the suppressions are readable")
}

async fn suppressions(store: &TestStore) -> Vec<Suppression> {
    store.config.suppressions(TENANT_A, None, 10).await.expect("the suppressions are readable").items
}

async fn release_expired(store: &TestStore) -> u64 {
    store.queue.release_expired_leases(store.now()).await.expect("leases are released")
}

async fn release_owned(store: &TestStore, owner: &str) -> u64 {
    store.queue.release_owned_leases(owner).await.expect("leases are released")
}

on_every_store! {
    async fn a_claim_returns_due_deliveries_oldest_first(store) {
        let early = store.accept(store.message_at(START, &["early@example.org"])).await;
        let late = store.accept(store.message_at(START + 10 * MINUTE, &["late@example.org"])).await;
        let middle = store.accept(store.message_at(START + 5 * MINUTE, &["middle@example.org"])).await;
        let first = store.claim_with(Claim { now: Some(START + 6 * MINUTE), lease: DAY, ..Claim::default() }).await;
        let first: Vec<Uuid> = first.iter().map(|delivery| delivery.message_id).collect();
        assert_eq!(first, [early.message_id, middle.message_id]);
        let second = store.claim_at(START + 11 * MINUTE).await;
        assert_eq!(only(second).message_id, late.message_id);
    }

    async fn every_row_of_a_batch_keeps_its_own_sender_domains_and_recipient(store) {
        let rows = [
            ("a@one.example", "r0@dest.example", Some("one.example")),
            ("a@one.example", "r1@dest.example", Some("one.example")),
            ("a@one.example", "r2@other.example", Some("one.example")),
            ("b@two.example", "r3@other.example", Some("two.example")),
            ("", "r4@other.example", None),
            ("", "r5@dest.example", None),
            ("a@one.example", "r6@dest.example", Some("one.example")),
            ("b@two.example", "r7@third.example", None),
            ("b@two.example", "r8@third.example", Some("two.example")),
        ];
        let mut accepted = Vec::new();
        for (number, (from, to, sending_domain)) in (0_u32..).zip(rows) {
            let message = store.message_at(START + number * std::time::Duration::from_millis(1), &[to]);
            let message = AcceptedMessage {
                envelope_from: address(from),
                sending_domain: sending_domain.map(str::to_owned),
                ..message
            };
            accepted.push(store.accept(message).await.message_id);
        }

        let claimed = store.claim_at(START + MINUTE).await;
        assert_eq!(claimed.len(), rows.len());
        for (message_id, (from, to, sending_domain)) in accepted.into_iter().zip(rows) {
            let delivery = claimed.iter().find(|delivery| delivery.message_id == message_id).expect("the row");
            assert_eq!(delivery.envelope_from.as_str(), from);
            assert_eq!(delivery.recipient.as_str(), to);
            assert_eq!(Some(delivery.recipient_domain.as_str()), to.split('@').nth(1));
            assert_eq!(delivery.sending_domain.as_deref(), sending_domain);
        }
    }

    async fn deliveries_due_together_are_claimed_in_id_order(store) {
        for number in 0..25 {
            store.accept_to(&[format!("r{number}@example.org").as_str()]).await;
        }

        let now = Some(START + MINUTE);
        let first = store.claim_with(Claim { max: 7, now, ..Claim::default() }).await;
        let rest = store.claim_with(Claim { now, ..Claim::default() }).await;
        assert_eq!((first.len(), rest.len()), (7, 18));
        let claimed: Vec<Uuid> = first.iter().chain(&rest).map(|delivery| delivery.delivery_id).collect();
        assert_eq!(claimed, sorted(claimed.clone()));
    }

    async fn a_claim_honours_its_maximum(store) {
        assert!(store.claim().await.is_empty());
        for number in 0..5 {
            store.accept(store.message_at(START + number * SECOND, &["alice@example.org"])).await;
        }

        store.clock.advance(MINUTE);
        for (max, expected) in [(2, 2), (10, 3), (10, 0), (0, 0)] {
            assert_eq!(store.claim_with(Claim { max, ..Claim::default() }).await.len(), expected);
        }
    }

    async fn a_leased_delivery_is_not_claimed_again_until_the_lease_expires(store) {
        store.accept(store.message()).await;
        let claimed = store.claim_one().await;
        assert_eq!(claimed.lease_until, START + MINUTE);
        assert!(store.claim_as("worker-2").await.is_empty());
        store.clock.advance(59 * SECOND);
        assert!(store.claim_as("worker-2").await.is_empty());
        store.clock.advance(2 * SECOND);
        let again = only(store.claim_as("worker-2").await);
        assert_eq!((again.delivery_id, again.attempt), (claimed.delivery_id, 0));
    }

    async fn parallel_workers_never_claim_the_same_delivery(store) {
        let messages = (0..60).map(|number| {
            let recipients = ["a", "b", "c", "d"].map(|name| format!("{name}{number}@example.org"));
            store.message_to(&recipients.each_ref().map(String::as_str))
        });
        together(messages.map(|message| store.accept(message))).await;
        let owners: Vec<String> = (0..8).map(|number| format!("w{number}")).collect();
        let claimed = together(owners.iter().map(|owner| async {
            let mut claimed = Vec::new();
            loop {
                let batch = store.claim_with(Claim { owner, max: 7, ..Claim::default() }).await;
                if batch.is_empty() {
                    return claimed;
                }

                claimed.extend(batch.into_iter().map(|delivery| delivery.delivery_id));
            }
        }))
        .await;
        let claimed: Vec<Uuid> = claimed.into_iter().flatten().collect();
        let distinct: BTreeSet<&Uuid> = claimed.iter().collect();
        assert_eq!((claimed.len(), distinct.len()), (240, 240));
    }

    async fn only_the_owner_extends_a_lease(store) {
        store.accept(store.message()).await;
        let delivery = store.claim_one().await.delivery_id;
        for (id, owner, until, expected) in [
            (delivery, "someone-else", START + HOUR, false),
            (ids::new_id(), "worker-1", START + HOUR, false),
            (delivery, "worker-1", START + 30 * MINUTE, true),
        ] {
            let extended = store.queue.extend_lease(id, owner, until).await.expect("the lease is checked");
            assert_eq!(extended, expected, "{owner}");
        }

        store.clock.advance(5 * MINUTE);
        assert!(store.claim_as("worker-2").await.is_empty());
        store.clock.advance(26 * MINUTE);
        assert_eq!(store.claim_as("worker-2").await.len(), 1);
    }

    async fn released_leases_can_be_claimed_without_counting_an_attempt(store) {
        store.accept_to(&["a@example.org", "b@example.org"]).await;
        let claimed = only(store.claim_with(Claim { max: 1, ..Claim::default() }).await);
        store.claim_with(Claim { max: 1, owner: "worker-2", ..Claim::default() }).await;
        assert_eq!(release_owned(&store, "worker-1").await, 1);
        assert_eq!(release_owned(&store, "nobody").await, 0);
        let again = only(store.claim_as("worker-3").await);
        assert_eq!((again.delivery_id, again.attempt), (claimed.delivery_id, 0));
    }

    async fn a_delivery_whose_holder_never_reported_may_be_a_duplicate(store) {
        store.accept(store.message()).await;
        let first = store.claim_one().await;
        assert!(!first.possible_duplicate);
        store.clock.advance(2 * MINUTE);
        let second = only(store.claim_as("worker-2").await);
        assert_eq!(second.delivery_id, first.delivery_id);
        assert!(second.possible_duplicate);
    }

    async fn a_report_after_the_lease_was_taken_over_records_a_possible_duplicate(store) {
        let message = store.accept(store.message()).await;
        let slow = store.claim_one().await;
        store.clock.advance(2 * MINUTE);
        let takeover = only(store.claim_as("worker-2").await);
        assert!(!slow.possible_duplicate && takeover.possible_duplicate);
        store.record(&slow, DeliveryOutcome::Delivered).await;
        if store.is_full() {
            let types = store.event_types(message.message_id).await;
            assert!(types.contains(&MessageEventType::Delivered));
            assert!(types.contains(&MessageEventType::PossibleDuplicate));
        }

        store.record(&takeover, DeliveryOutcome::Delivered).await;
        assert_eq!(store.queue_statistics().await.leased, 0);
    }

    async fn an_expired_lease_leaves_a_doubt_and_a_graceful_release_does_not(store) {
        store.accept_to(&["a@example.org", "b@example.org"]).await;
        assert_eq!(store.claim().await.len(), 2);
        assert_eq!(release_owned(&store, "worker-1").await, 2);
        let graceful = store.claim_as("worker-2").await;
        assert!(graceful.iter().all(|delivery| !delivery.possible_duplicate));
        store.clock.advance(2 * MINUTE);
        assert_eq!(release_expired(&store).await, 2);
        let after_crash = store.claim_as("worker-3").await;
        assert_eq!(after_crash.len(), 2);
        assert!(after_crash.iter().all(|delivery| delivery.possible_duplicate));
    }

    async fn only_expired_leases_are_released(store) {
        store.accept_to(&["a@example.org", "b@example.org"]).await;
        store.claim_with(Claim { max: 1, ..Claim::default() }).await;
        store.claim_with(Claim { max: 1, lease: 10 * MINUTE, owner: "worker-2", ..Claim::default() }).await;
        store.clock.advance(2 * MINUTE);
        assert_eq!(release_expired(&store).await, 1);
        let statistics = store.queue_statistics().await;
        assert_eq!((statistics.leased, statistics.queued), (1, 1));
    }

    async fn expired_deliveries_are_claimed_only_as_expired(store) {
        let message = AcceptedMessage { expires_at: START + HOUR, ..store.message() };
        let message = store.accept(message).await;
        let claim_expired = async |owner: &str| {
            store.queue.claim_expired(owner, 10, store.now()).await.expect("the queue is readable")
        };
        assert!(claim_expired("reaper").await.is_empty());
        store.clock.advance(2 * HOUR);
        assert!(store.claim().await.is_empty());
        let expired = only(claim_expired("reaper").await);
        assert_eq!(expired.message_id, message.message_id);
        assert!(claim_expired("reaper-2").await.is_empty());
        store.record(&expired, DeliveryOutcome::Expired).await;
        assert_eq!(store.queue_statistics().await.queued, 0);
        assert_eq!(store.raw_of(message.message_id).await, None);
    }

    async fn a_leased_delivery_is_not_claimed_as_expired(store) {
        store.accept(AcceptedMessage { expires_at: START + HOUR, ..store.message() }).await;
        assert_eq!(store.claim_with(Claim { lease: 3 * HOUR, ..Claim::default() }).await.len(), 1);
        store.clock.advance(2 * HOUR);
        let expired = store.queue.claim_expired("reaper", 10, store.now()).await.expect("the queue is readable");
        assert!(expired.is_empty());
    }

    async fn queue_statistics_count_every_state(store) {
        for (minutes, size) in [(0, 1000), (1, 500), (2, 250)] {
            let message = store.message_at(START + minutes * MINUTE, &["alice@example.org"]);
            store.accept(AcceptedMessage { raw: store.raw(size), ..message }).await;
        }

        store.clock.advance(3 * MINUTE);
        store.claim_with(Claim { max: 1, ..Claim::default() }).await;
        let second = only(store.claim_with(Claim { max: 1, ..Claim::default() }).await);
        store.defer(&second, store.now() + HOUR).await;
        let statistics = store.queue_statistics().await;
        assert_eq!((statistics.queued, statistics.leased, statistics.deferred), (1, 1, 1));
        assert_eq!(statistics.spool_bytes, 1750);
        assert_eq!(statistics.oldest_due_at, Some(START + 2 * MINUTE));
    }

    async fn the_spool_is_freed_with_the_last_recipient_even_when_a_report_repeats(store) {
        let message = store.accept_to(&["a@example.org", "b@example.org"]).await;
        let claimed = store.claim().await;
        for _ in 0..2 {
            store.record(&claimed[0], DeliveryOutcome::Delivered).await;
            assert!(store.raw_of(message.message_id).await.is_some());
            assert_eq!(store.queue_statistics().await.leased, 1);
        }

        store.record(&claimed[1], DeliveryOutcome::Delivered).await;
        assert_eq!(store.raw_of(message.message_id).await, None);
        assert_eq!(store.queue_statistics().await, eggmail_storage::records::QueueStatistics::default());
    }

    async fn a_deferral_reschedules_with_a_counted_attempt_and_the_error(store) {
        store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        let retry_at = START + 5 * MINUTE;
        let deferral = DeliveryAttempt {
            smtp_code: Some(451),
            enhanced_code: Some("4.2.1".to_owned()),
            message: Some("mailbox busy".to_owned()),
            ..store.attempt(&delivery, DeliveryOutcome::Deferred { next_attempt_at: retry_at })
        };
        store.record_attempt(deferral).await;
        assert!(store.claim_as("worker-2").await.is_empty());
        store.clock.set_wall_clock(retry_at - SECOND);
        assert!(store.claim_as("worker-2").await.is_empty());
        store.clock.set_wall_clock(retry_at);
        let again = only(store.claim_as("worker-2").await);
        assert_eq!((again.delivery_id, again.attempt), (delivery.delivery_id, 1));
        let error = again.last_error.as_deref().expect("the last error is kept");
        assert!(error.contains("451") && error.contains("mailbox busy"), "{error}");
        store.defer(&again, retry_at + 30 * MINUTE).await;
        store.clock.set_wall_clock(retry_at + 30 * MINUTE);
        assert_eq!(store.claim_one().await.attempt, 2);
    }

    async fn a_held_delivery_is_only_rescheduled(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        let message = store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        let retry_at = START + 5 * MINUTE;
        let hold = DeliveryAttempt {
            message: Some("rate limited".to_owned()),
            webhook_events: vec![draft("message.deferred")],
            ..store.attempt(&delivery, DeliveryOutcome::Held { next_attempt_at: retry_at })
        };
        store.record_attempt(hold).await;
        assert!(store.claim_as("worker-2").await.is_empty());
        store.clock.set_wall_clock(retry_at);
        let again = only(store.claim_as("worker-2").await);
        assert_eq!((again.delivery_id, again.attempt), (delivery.delivery_id, 0));
        assert_eq!(again.last_error.as_deref(), Some("rate limited"));
        assert!(store.claim_webhooks_at(START + DAY).await.is_empty());
        assert_eq!(count(&store.hourly(None).await, StatCounter::Deferred), 0);
        assert!(store.recent_events(None, 10).await.is_empty());
        if store.is_full() {
            assert_eq!(store.event_types(message.message_id).await, [MessageEventType::Queued]);
            assert_eq!(store.status(message.message_id).await.as_deref(), Some("queued"));
        }

        store.defer(&again, retry_at + MINUTE).await;
        store.clock.set_wall_clock(retry_at + MINUTE);
        assert_eq!(store.claim_one().await.attempt, 1);
    }

    async fn a_hard_bounce_suppresses_the_recipient_and_removes_the_delivery(store) {
        store.accept_to(&["Bad.User@Example.org"]).await;
        let delivery = store.claim_one().await;
        assert!(!is_suppressed(&store, TENANT_A, "bad.user@example.org").await);
        let bounce = DeliveryAttempt {
            smtp_code: Some(550),
            suppress: Some(SuppressionReason::HardBounce),
            ..store.attempt(&delivery, DeliveryOutcome::Failed)
        };
        store.record_attempt(bounce).await;
        assert!(is_suppressed(&store, TENANT_A, "bad.user@example.org").await);
        assert!(!is_suppressed(&store, TENANT_B, "bad.user@example.org").await);
        let suppression = only(suppressions(&store).await);
        assert_eq!(suppression.reason, SuppressionReason::HardBounce);
        assert_eq!(suppression.message_id, Some(delivery.message_id));
        assert!(store.claim_at(START + DAY).await.is_empty());
    }

    async fn a_bounce_recorded_again_after_a_crash_keeps_one_suppression(store) {
        store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        let before_the_crash = Suppression {
            tenant_id: TENANT_A,
            address: "alice@example.org".to_owned(),
            reason: SuppressionReason::HardBounce,
            source: Some("pre-crash".to_owned()),
            created_at: START,
            message_id: Some(delivery.message_id),
        };
        store.config.add_suppression(&before_the_crash).await.expect("the suppression is saved");
        let bounce = DeliveryAttempt {
            suppress: Some(SuppressionReason::HardBounce),
            ..store.attempt(&delivery, DeliveryOutcome::Failed)
        };
        store.record_attempt(bounce).await;
        assert_eq!(suppressions(&store).await.len(), 1);
    }

    async fn every_final_outcome_removes_the_delivery_and_frees_the_spool(store) {
        for outcome in [
            DeliveryOutcome::Expired,
            DeliveryOutcome::Suppressed,
            DeliveryOutcome::Cancelled,
            DeliveryOutcome::Failed,
        ] {
            let message = store.accept(store.message()).await;
            let delivery = store.claim_one().await;
            store.record(&delivery, outcome).await;
            assert_eq!(store.raw_of(message.message_id).await, None, "{outcome:?}");
            assert!(store.claim_at(START + 30 * DAY).await.is_empty(), "{outcome:?}");
        }
    }

    async fn a_delivery_aborted_by_a_switch_is_queued_again_unchanged(store) {
        store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        store.record(&delivery, DeliveryOutcome::AbortedBySwitch).await;
        let again = only(store.claim_as("worker-2").await);
        assert_eq!(again, delivery);
    }

    async fn a_possible_duplicate_is_flagged_on_the_queued_delivery_and_in_history(store) {
        let message = store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        let aborted = DeliveryAttempt {
            possible_duplicate: true,
            ..store.attempt(&delivery, DeliveryOutcome::AbortedBySwitch)
        };
        store.record_attempt(aborted).await;
        let again = only(store.claim_as("worker-2").await);
        assert!(again.possible_duplicate);
        let types = store.event_types(message.message_id).await;
        if store.is_full() {
            assert!(types.contains(&MessageEventType::AbortedBySwitch));
            assert!(types.contains(&MessageEventType::PossibleDuplicate));
        } else {
            assert!(types.is_empty());
        }

        store.record(&again, DeliveryOutcome::Delivered).await;
    }

    async fn statistics_count_each_outcome(store) {
        let recipients = ["a", "b", "c", "d", "e", "f"].map(|name| format!("{name}@one.example"));
        let message = store.message_to(&recipients.each_ref().map(String::as_str));
        store.accept(AcceptedMessage { sending_domain: Some("s.example".to_owned()), ..message }).await;
        let claimed = store.claim().await;
        let complaint = DeliveryAttempt {
            suppress: Some(SuppressionReason::Complaint),
            ..store.attempt(&claimed[3], DeliveryOutcome::Failed)
        };
        store.record(&claimed[0], DeliveryOutcome::Delivered).await;
        store.record(&claimed[1], DeliveryOutcome::Delivered).await;
        store.defer(&claimed[2], START + HOUR).await;
        store.record_attempt(complaint).await;
        store.record(&claimed[4], DeliveryOutcome::Suppressed).await;
        store.record(&claimed[5], DeliveryOutcome::Expired).await;
        let row = only(store.hourly(Some(TENANT_A)).await);
        for (counter, expected) in [
            (StatCounter::Accepted, 6),
            (StatCounter::Delivered, 2),
            (StatCounter::Deferred, 1),
            (StatCounter::HardBounce, 1),
            (StatCounter::Complained, 1),
            (StatCounter::Suppressed, 1),
            (StatCounter::Expired, 1),
        ] {
            assert_eq!(row.counts.get(counter), expected, "{counter:?}");
        }
    }

    async fn an_event_goes_to_the_enabled_subscribed_endpoints_of_the_tenant(store) {
        let subscribed = store.add_endpoint(TENANT_A, true, &["message.delivered"]).await;
        let to_everything = store.add_endpoint(TENANT_A, true, &["*"]).await;
        store.add_endpoint(TENANT_A, false, &["message.delivered"]).await;
        store.add_endpoint(TENANT_A, true, &["message.bounced"]).await;
        store.add_endpoint(TENANT_A, true, &[]).await;
        store.add_endpoint(TENANT_B, true, &["message.delivered"]).await;
        store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        let event = WebhookEventDraft { payload_json: r#"{"id":1}"#.to_owned(), ..draft("message.delivered") };
        let attempt = DeliveryAttempt {
            webhook_events: vec![event.clone()],
            ..store.attempt(&delivery, DeliveryOutcome::Delivered)
        };
        store.record_attempt(attempt).await;
        let items = store.claim_webhooks().await;
        assert_eq!(sorted(items.iter().map(|item| item.endpoint_id)), sorted([subscribed, to_everything]));
        for item in &items {
            assert_eq!((item.tenant_id, item.event_id, item.attempt), (TENANT_A, event.event_id, 0));
            assert_eq!((&item.event_type, &item.payload_json), (&event.event_type, &event.payload_json));
        }
    }

    async fn several_events_give_separate_rows_and_follow_endpoint_changes(store) {
        let endpoint = store.add_endpoint(TENANT_A, true, &["a.event", "b.event"]).await;
        store.accept_to(&["x@example.org", "y@example.org"]).await;
        let claimed = store.claim().await;
        let record = async |delivery, events: &[&str]| {
            let attempt = DeliveryAttempt {
                webhook_events: events.iter().map(|event| draft(event)).collect(),
                ..store.attempt(delivery, DeliveryOutcome::Delivered)
            };
            store.record_attempt(attempt).await;
        };
        record(&claimed[0], &["a.event", "b.event", "c.event"]).await;
        let items = store.webhooks.claim("d", 100, store.now(), DAY).await.expect("the outbox is readable");
        assert_eq!(items.len(), 2);
        store.config.disable_webhook_endpoint(endpoint, "gone", store.now()).await.expect("the endpoint is changed");
        record(&claimed[1], &["a.event"]).await;
        assert!(store.claim_webhooks_at(START + HOUR).await.is_empty());
    }

    async fn a_retained_raw_message_moves_to_history_with_the_last_recipient(store) {
        let message = store.message_to(&["a@example.org", "b@example.org"]);
        let message = store.accept(AcceptedMessage { retain_raw: true, raw: store.raw(5000), ..message }).await;
        let id = message.message_id;
        let claimed = store.claim().await;
        store.record(&claimed[0], DeliveryOutcome::Delivered).await;
        assert_eq!(store.retained(TENANT_A, id).await, None);
        assert!(store.raw_of(id).await.is_some());
        store.record(&claimed[1], DeliveryOutcome::Delivered).await;
        assert_eq!(store.raw_of(id).await, None);
        let retained = store.retained(TENANT_A, id).await;
        if store.is_full() {
            assert_eq!(retained, Some(message.raw));
            assert_eq!(store.retained(TENANT_B, id).await, None);
            assert!(store.detail(id).await.expect("the message is recorded").raw_retained);
        } else {
            assert_eq!(retained, None);
        }
    }

    async fn a_raw_message_is_not_retained_unless_requested(store) {
        let message = store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        store.record(&delivery, DeliveryOutcome::Delivered).await;
        assert_eq!(store.retained(TENANT_A, message.message_id).await, None);
        if store.is_full() {
            assert!(!store.detail(message.message_id).await.expect("the message is recorded").raw_retained);
        }
    }

    async fn recent_events_name_outcomes_without_content(store) {
        store.accept_to(&["a@one.example", "b@two.example"]).await;
        let claimed = store.claim().await;
        let to = |domain: &str| claimed.iter().find(|delivery| delivery.recipient_domain == domain).expect("a row");
        store.record(to("one.example"), DeliveryOutcome::Delivered).await;
        store.clock.advance(SECOND);
        let deferral = DeliveryAttempt {
            smtp_code: Some(451),
            enhanced_code: Some("4.7.1".to_owned()),
            message: Some("secret text".to_owned()),
            ..store.attempt(to("two.example"), DeliveryOutcome::Deferred { next_attempt_at: START + HOUR })
        };
        store.record_attempt(deferral).await;
        store.flush().await;
        let events = store.recent_events(None, 10).await;
        let types: Vec<&str> = events.iter().map(|event| event.event_type.as_str()).collect();
        assert_eq!(types, ["deferred", "delivered"]);
        assert_eq!(events[0].recipient_domain, "two.example");
        assert_eq!(events[0].detail.as_deref(), Some("451 4.7.1"));
        assert!(store.recent_events(Some(TENANT_B), 10).await.is_empty());
        assert_eq!(store.recent_events(Some(TENANT_A), 1).await.len(), 1);
    }
}

on_full_stores! {
    async fn events_follow_the_attempts_and_carry_their_details(store) {
        let message = store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        let deferral = DeliveryAttempt {
            smtp_code: Some(451),
            enhanced_code: Some("4.7.1".to_owned()),
            message: Some("try later".to_owned()),
            ..store.attempt(&delivery, DeliveryOutcome::Deferred { next_attempt_at: START + MINUTE })
        };
        store.record_attempt(deferral).await;
        store.clock.advance(2 * MINUTE);
        let again = store.claim_one().await;
        let delivered = store.attempt(&again, DeliveryOutcome::Delivered);
        store.record_attempt(delivered.clone()).await;
        let events = store.events(message.message_id).await;
        let types: Vec<MessageEventType> = events.iter().map(|event| event.event_type).collect();
        assert_eq!(types, [MessageEventType::Queued, MessageEventType::Deferred, MessageEventType::Delivered]);
        let deferred = &events[1];
        assert_eq!(deferred.smtp_code, Some(451));
        assert_eq!(deferred.enhanced_code.as_deref(), Some("4.7.1"));
        assert_eq!(deferred.message.as_deref(), Some("try later"));
        assert_eq!(deferred.delivery_id, Some(delivery.delivery_id));
        assert_eq!(deferred.recipient.as_deref(), Some("alice@example.org"));
        assert_eq!(events[2].mx_host.as_deref(), Some("mx.example.org"));
        assert_eq!(events[2].route.as_deref(), Some("direct"));
        assert_eq!(events[2].tls, delivered.tls);
        assert_eq!(store.status(message.message_id).await.as_deref(), Some("delivered"));
    }

    async fn the_status_of_a_message_combines_its_recipients(store) {
        let id = store.accept_to(&["a@example.org", "b@example.org", "c@example.org"]).await.message_id;
        let claimed = store.claim().await;
        store.record(&claimed[0], DeliveryOutcome::Delivered).await;
        assert_eq!(store.status(id).await.as_deref(), Some("queued"));
        store.defer(&claimed[1], START + HOUR).await;
        assert_eq!(store.status(id).await.as_deref(), Some("deferred"));
        store.record(&claimed[2], DeliveryOutcome::Failed).await;
        assert_eq!(store.status(id).await.as_deref(), Some("deferred"));
        store.clock.advance(2 * HOUR);
        let rest = store.claim_one().await;
        store.record(&rest, DeliveryOutcome::Expired).await;
        assert_eq!(store.status(id).await.as_deref(), Some("partial"));
    }
}
