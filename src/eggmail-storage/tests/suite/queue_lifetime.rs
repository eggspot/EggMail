use std::collections::HashMap;
use std::time::Duration;

use eggmail_storage::options::RetentionOptions;
use eggmail_storage::records::{
    AcceptedMessage, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, IntakeResult, MaintenanceReport,
    MessageEventType, MessageQuery, QueueStatistics, StatCounter, StatKey, WebhookAttempt, WebhookAttemptResult,
};
use eggmail_testkit::{Random, accelerated};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::harness::{
    Claim, DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, draft, key, only, sorted, together,
};

const SECOND: Duration = Duration::from_secs(1);

fn retry_delay(attempts_made: usize) -> Duration {
    match attempts_made {
        1 => 2 * MINUTE,
        2 => 5 * MINUTE,
        3 => 15 * MINUTE,
        4 => 30 * MINUTE,
        5 => HOUR,
        6 => 2 * HOUR,
        _ => 4 * HOUR,
    }
}

async fn claim_expired(store: &TestStore, owner: &str, now: OffsetDateTime) -> Vec<ClaimedDelivery> {
    store.queue.claim_expired(owner, 100, now).await.expect("the queue is readable")
}

async fn claim_all(store: &TestStore) -> Vec<ClaimedDelivery> {
    store.claim_with(Claim { max: 1000, ..Claim::default() }).await
}

async fn defer_all_due(store: &TestStore) {
    for delivery in claim_all(store).await {
        store.defer(&delivery, store.now() + 4 * HOUR).await;
    }
}

async fn assert_queue_is_empty(store: &TestStore) {
    assert_eq!(store.queue_statistics().await, QueueStatistics::default());
    assert_eq!(store.rows_in("delivery_queue").await, 0);
    assert_eq!(store.rows_in("message_spool").await, 0);
}

fn rows_of(reports: &[MaintenanceReport], job: &str) -> u64 {
    reports.iter().filter(|report| report.job == job).map(|report| report.rows).sum()
}

async fn repeat(store: &TestStore, name: &str) -> IntakeResult {
    let message = AcceptedMessage { idempotency: key(name), ..store.message() };
    store.queue.accept(message).await.expect("the message is answered")
}

on_every_store! {
    async fn a_message_deferred_on_every_attempt_expires_once_at_the_end_of_its_lifetime(store) {
        let message = store.accept_to(&["slow@example.org"]).await;
        let mut attempts: Vec<OffsetDateTime> = Vec::new();
        let mut due = store.now();
        while due < message.expires_at {
            if !attempts.is_empty() {
                store.clock.set_wall_clock(due - SECOND);
                assert!(store.claim().await.is_empty(), "attempt {} came early", attempts.len());
                assert!(claim_expired(&store, "reaper", store.now()).await.is_empty());
            }

            store.clock.set_wall_clock(due);
            let delivery = store.claim_one().await;
            assert_eq!(delivery.attempt, attempts.len() as i64);
            assert!(!delivery.possible_duplicate);
            attempts.push(due);
            due += retry_delay(attempts.len());
            store.defer(&delivery, due).await;
        }

        let waits: Vec<i64> = attempts.windows(2).map(|pair| (pair[1] - pair[0]).whole_minutes()).collect();
        assert_eq!(attempts[0], message.received_at);
        assert_eq!(waits[..7], [2, 5, 15, 30, 60, 120, 240]);
        assert!(waits[7..].iter().all(|minutes| *minutes == 240));
        assert_eq!(attempts.len(), 36);

        store.clock.set_wall_clock(message.expires_at - SECOND);
        assert!(claim_expired(&store, "reaper", store.now()).await.is_empty());
        store.clock.set_wall_clock(message.expires_at);
        assert!(store.claim().await.is_empty());
        let reapers = ["reaper-0", "reaper-1", "reaper-2", "reaper-3"];
        let swept = together(reapers.into_iter().map(|owner| claim_expired(&store, owner, message.expires_at))).await;
        let expired = only(swept.into_iter().flatten().collect());
        assert_eq!((expired.message_id, expired.attempt), (message.message_id, 36));
        assert!(claim_expired(&store, "reaper-late", store.now()).await.is_empty());

        store.record(&expired, DeliveryOutcome::Expired).await;
        store.clock.advance(DAY);
        assert!(claim_expired(&store, "reaper-late", store.now()).await.is_empty());
        assert!(store.claim().await.is_empty());
        store.maintain().await;
        assert_queue_is_empty(&store).await;
        if store.is_full() {
            assert_eq!(store.status(message.message_id).await.as_deref(), Some("expired"));
            let types = store.event_types(message.message_id).await;
            assert_eq!(types.iter().filter(|event_type| **event_type == MessageEventType::Expired).count(), 1);
        }
    }

    async fn many_deferred_messages_are_each_expired_by_one_replica_at_the_first_sweep(store) {
        let seed = accelerated::seed(20_261_016);
        let mut random = Random::new(seed);
        let count = accelerated::scaled(24);
        let between_messages = 15 * HOUR / u32::try_from(count).expect("a scale of thousands at most");
        let mut expiries: HashMap<Uuid, OffsetDateTime> = HashMap::new();
        for number in 0..count {
            let recipient = format!("slow{number}@example.org");
            let message = store.message_to(&[recipient.as_str()]);
            let extra = MINUTE * u32::try_from(random.below(600)).expect("a few hours");
            let message = store.accept(AcceptedMessage { expires_at: message.expires_at + extra, ..message }).await;
            expiries.insert(message.message_id, message.expires_at);
            defer_all_due(&store).await;
            store.clock.advance(between_messages);
        }

        let mut expired: HashMap<Uuid, OffsetDateTime> = HashMap::new();
        let last_expiry = expiries.values().max().copied().expect("there are messages");
        let mut sweeps = 0;
        while store.now() < last_expiry + HOUR {
            let now = store.now();
            let mut owners = vec!["r0", "r1", "r2"];
            let first = random.below(owners.len());
            owners.rotate_left(first);
            for delivery in together(owners.into_iter().map(|owner| claim_expired(&store, owner, now))).await.concat() {
                let message_id = delivery.message_id;
                assert_eq!(expired.insert(message_id, now), None, "seed {seed}: two sweepers got {message_id}");
                let expiry = expiries[&message_id];
                assert!(expiry <= now && expiry > now - HOUR, "seed {seed}: {message_id} expired at {now}");
                store.record(&delivery, DeliveryOutcome::Expired).await;
            }

            defer_all_due(&store).await;
            if sweeps % 12 == 0 {
                store.maintain().await;
            }

            sweeps += 1;
            store.clock.advance(HOUR);
        }

        assert_eq!(expired.len(), count, "seed {seed}");
        assert_queue_is_empty(&store).await;
    }

    async fn a_worker_that_keeps_dying_flags_a_possible_duplicate_and_counts_no_attempt(store) {
        let message = store.accept_to(&["flaky@example.org"]).await;
        for cycle in 0..accelerated::scaled(120) {
            let owner = format!("worker-{cycle}");
            let delivery = only(store.claim_as(&owner).await);
            assert_eq!((delivery.possible_duplicate, delivery.attempt), (cycle > 0, 0), "cycle {cycle}");
            let extend = async |owner: &str| {
                let until = store.now() + MINUTE;
                let extended = store.queue.extend_leases(&[delivery.delivery_id], owner, until).await;
                extended.expect("the lease is answered")
            };
            store.clock.advance(MINUTE - SECOND);
            assert!(store.claim_as("thief").await.is_empty());
            assert_eq!(extend(&owner).await, 1);
            assert_eq!(extend("somebody-else").await, 0);
            store.clock.advance(MINUTE - SECOND);
            assert!(store.claim_as("thief").await.is_empty());
            let release = async || store.queue.release_expired_leases(store.now()).await.expect("leases are released");
            assert_eq!(release().await, 0);
            store.clock.advance(SECOND);
            if cycle % 2 == 0 {
                assert_eq!(release().await, 1);
                assert_eq!(release().await, 0);
            }

            if cycle % 10 == 0 {
                store.maintain().await;
            }
        }

        let last = store.claim_one().await;
        assert!(last.possible_duplicate);
        let delivered = DeliveryAttempt { possible_duplicate: true, ..store.attempt(&last, DeliveryOutcome::Delivered) };
        store.record_attempt(delivered).await;
        assert!(store.claim().await.is_empty());
        if store.is_full() {
            assert!(store.events(message.message_id).await.len() <= 4);
            assert_eq!(store.status(message.message_id).await.as_deref(), Some("delivered"));
        }
    }

    async fn an_idempotency_key_blocks_a_repeat_for_its_lifetime_and_no_longer(store) {
        let lifetime = store.options.queue.idempotency_key_lifetime;
        let accepted_at = store.now();
        let first = repeat(&store, "order-4711").await;
        assert!(first.is_accepted());
        let of_b = AcceptedMessage { tenant_id: TENANT_B, idempotency: key("order-4711"), ..store.message() };
        store.accept(of_b).await;

        store.clock.set_wall_clock(accepted_at + lifetime - SECOND);
        store.maintain().await;
        let repeated = repeat(&store, "order-4711").await;
        assert_eq!((repeated.is_accepted(), repeated.message_id()), (false, first.message_id()));
        assert_eq!(store.rows_in("api_idempotency_key").await, 2);

        store.clock.set_wall_clock(accepted_at + lifetime);
        let second = repeat(&store, "order-4711").await;
        assert!(second.is_accepted());
        store.clock.set_wall_clock(accepted_at + 2 * lifetime - SECOND);
        assert_eq!(repeat(&store, "order-4711").await.message_id(), second.message_id());
        store.maintain().await;
        assert_eq!(store.rows_in("api_idempotency_key").await, 1);
        store.clock.advance(SECOND);
        store.maintain().await;
        assert_eq!(store.rows_in("api_idempotency_key").await, 0);
    }

    async fn a_key_used_every_day_never_accumulates_rows(store) {
        for day in 0..accelerated::scaled(40) {
            for name in ["daily-0", "daily-1", "daily-2"] {
                assert!(repeat(&store, name).await.is_accepted(), "day {day}");
                assert!(!repeat(&store, name).await.is_accepted(), "day {day}");
            }

            for delivery in store.claim().await {
                store.record(&delivery, DeliveryOutcome::Delivered).await;
            }

            store.maintain().await;
            assert_eq!(store.rows_in("api_idempotency_key").await, 3, "day {day}");
            store.clock.advance(DAY);
        }
    }

    async fn an_old_backlog_is_cleaned_while_intake_and_claims_carry_on(store) {
        let store = store
            .reopen_with(|options| {
                options.content.retention_days = 6;
                options.retention = RetentionOptions {
                    metadata_days: 12,
                    webhook_outbox_days: 3,
                    webhook_attempt_log_days: 3,
                    stats_hourly_days: 5,
                    stats_daily_days: 0,
                    ..RetentionOptions::default()
                };
            })
            .await;
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        let per_day = accelerated::scaled(40);
        for day in 0..3 {
            store.clock.set_wall_clock(START + DAY * day);
            for number in 0..per_day {
                store.accept_to(&[format!("old{day}-{number}@example.org").as_str()]).await;
                let series = StatKey {
                    hour_start: store.now(),
                    tenant_id: TENANT_A,
                    sending_domain: "s.example".to_owned(),
                    recipient_domain: format!("dom{}.example", number % 12),
                };
                store.statistics.add(series, StatCounter::Accepted, 1);
            }

            for delivery in claim_all(&store).await {
                let webhook_events = vec![draft("message.delivered")];
                let attempt = store.attempt(&delivery, DeliveryOutcome::Delivered);
                store.record_attempt(DeliveryAttempt { webhook_events, ..attempt }).await;
            }

            let due = store.webhooks.claim("dispatcher", 1000, store.now(), MINUTE).await.expect("readable");
            assert_eq!(due.len(), per_day);
            for item in due {
                let attempt = WebhookAttempt {
                    outbox_id: item.id,
                    at: store.now(),
                    status_code: Some(200),
                    duration: Duration::from_millis(2),
                    error_class: None,
                    response_snippet: None,
                    event_type: None,
                };
                let completed = store.webhooks.complete(item.id, &attempt, WebhookAttemptResult::Delivered).await;
                completed.expect("the result is recorded");
            }
        }

        store.flush().await;
        store.clock.set_wall_clock(START + 63 * DAY);
        let carry_on = async {
            let mut accepted = Vec::new();
            for number in 0..25 {
                accepted.push(store.accept_to(&[format!("new{number}@example.org").as_str()]).await.message_id);
                for delivery in store.claim().await {
                    store.record(&delivery, DeliveryOutcome::Delivered).await;
                }
            }

            accepted
        };
        let (reports, fresh) = tokio::join!(store.maintain(), carry_on);
        assert!(rows_of(&reports, "retention.webhook_outbox") >= 3 * per_day as u64);
        assert!(rows_of(&reports, "retention.webhook_attempts") >= 3 * per_day as u64);

        store.maintain().await;
        assert_eq!(store.rows_in("webhook_outbox").await, 0);
        assert_eq!(store.rows_in("webhook_attempt").await, 0);
        assert_queue_is_empty(&store).await;
        assert!(store.claim().await.is_empty());
        if store.is_full() {
            assert_eq!(store.rows_in("message_index").await, 25);
            let query = MessageQuery { limit: 500, ..MessageQuery::default() };
            let page = store.history.search(&query).await.expect("the history is readable");
            assert_eq!(sorted(page.items.iter().map(|item| item.message_id)), sorted(fresh));
        }
    }
}
