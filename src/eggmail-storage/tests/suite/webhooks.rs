use std::time::Duration;

use eggmail_core::ids;
use eggmail_storage::records::{
    AcceptedMessage, DeliveryAttempt, DeliveryOutcome, WebhookAttempt, WebhookAttemptResult, WebhookEventDraft,
    WebhookOutboxItem,
};
use eggmail_storage::stores::webhooks::PLATFORM_ENDPOINT_ID;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::harness::{DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, draft, only, sorted, together};

const SECOND: Duration = Duration::from_secs(1);

async fn seed(store: &TestStore, tenant_id: Uuid, count: usize) {
    for number in 0..count {
        let message = store.message_to(&[format!("r{number}@example.org").as_str()]);
        store.accept(AcceptedMessage { tenant_id, ..message }).await;
    }

    for delivery in store.claim().await {
        let payload_json = format!(r#"{{"to":"{}"}}"#, delivery.recipient.local_part());
        let attempt = DeliveryAttempt {
            webhook_events: vec![WebhookEventDraft { payload_json, ..draft("message.delivered") }],
            ..store.attempt(&delivery, DeliveryOutcome::Delivered)
        };
        store.record_attempt(attempt).await;
    }
}

async fn claim(
    store: &TestStore,
    owner: &str,
    max: usize,
    now: OffsetDateTime,
    lease: Duration,
) -> Vec<WebhookOutboxItem> {
    store.webhooks.claim(owner, max, now, lease).await.expect("the outbox is readable")
}

pub(crate) fn answered(item_id: Uuid, at: OffsetDateTime, status_code: u16) -> WebhookAttempt {
    WebhookAttempt {
        outbox_id: item_id,
        at,
        status_code: Some(status_code),
        duration: Duration::from_millis(35),
        error_class: (status_code >= 500).then(|| "http_5xx".to_owned()),
        response_snippet: Some(format!("status {status_code}")),
        event_type: None,
    }
}

async fn complete(store: &TestStore, item_id: Uuid, status_code: u16, result: WebhookAttemptResult) {
    let attempt = answered(item_id, store.now(), status_code);
    store.webhooks.complete(item_id, &attempt, result).await.expect("the result is recorded");
}

async fn attempts(store: &TestStore, tenant_id: Uuid, endpoint_id: Uuid, max: usize) -> Vec<WebhookAttempt> {
    store.webhooks.attempts(tenant_id, endpoint_id, max).await.expect("the attempt log is readable")
}

async fn replay(store: &TestStore, tenant_id: Uuid, item_id: Uuid) -> bool {
    store.webhooks.replay(tenant_id, item_id, store.now()).await.expect("the replay is answered")
}

async fn with_retention(store: TestStore, outbox_days: u32, attempt_log_days: u32) -> TestStore {
    store
        .reopen_with(|options| {
            options.retention.webhook_outbox_days = outbox_days;
            options.retention.webhook_attempt_log_days = attempt_log_days;
        })
        .await
}

on_every_store! {
    async fn a_targeted_event_reaches_only_the_named_enabled_endpoint(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        let narrow = store.add_endpoint(TENANT_A, true, &["message.bounced"]).await;
        let disabled = store.add_endpoint(TENANT_A, false, &["*"]).await;
        let foreign = store.add_endpoint(TENANT_B, true, &["*"]).await;
        let event = draft("webhook.test");
        let enqueue = async |endpoint_id| {
            let queued = store.webhooks.enqueue_for_endpoint(TENANT_A, endpoint_id, &event, store.now()).await;
            queued.expect("the event is answered")
        };
        let id = enqueue(narrow).await.expect("the event is queued");
        for endpoint_id in [disabled, foreign, ids::new_id()] {
            assert_eq!(enqueue(endpoint_id).await, None);
        }

        let item = only(store.claim_webhooks().await);
        assert_eq!((item.id, item.endpoint_id, item.event_id), (id, narrow, event.event_id));
        assert_eq!((&item.event_type, &item.payload_json), (&event.event_type, &event.payload_json));
    }

    async fn an_event_for_the_platform_needs_no_endpoint_and_no_tenant_can_replay_it(store) {
        let event = draft("domain.status.changed");
        let queued = store.webhooks.enqueue_for_platform(TENANT_A, &event, store.now()).await;
        let id = queued.expect("the event is queued");
        let item = only(store.claim_webhooks().await);
        assert_eq!((item.id, item.endpoint_id, item.tenant_id), (id, PLATFORM_ENDPOINT_ID, TENANT_A));
        complete(&store, id, 410, WebhookAttemptResult::Failed).await;
        assert!(!replay(&store, TENANT_A, id).await);
        assert_eq!(attempts(&store, TENANT_A, PLATFORM_ENDPOINT_ID, 10).await.len(), 1);
    }

    async fn an_event_goes_to_every_subscribed_enabled_endpoint_of_the_tenant(store) {
        let everything = store.add_endpoint(TENANT_A, true, &["*"]).await;
        let bounces = store.add_endpoint(TENANT_A, true, &["message.bounced"]).await;
        store.add_endpoint(TENANT_A, false, &["*"]).await;
        store.add_endpoint(TENANT_B, true, &["*"]).await;
        let bounce = draft("message.bounced");
        for (tenant_id, event, expected) in
            [(TENANT_A, &bounce, 2), (TENANT_A, &draft("message.delivered"), 1), (Uuid::new_v4(), &bounce, 0)]
        {
            let queued = store.webhooks.enqueue(tenant_id, event, store.now()).await.expect("the event is answered");
            assert_eq!(queued, expected);
        }

        let items = store.claim_webhooks().await;
        assert_eq!(items.len(), 3);
        let of_bounce = items.iter().filter(|item| item.event_id == bounce.event_id).map(|item| item.endpoint_id);
        assert_eq!(sorted(of_bounce), sorted([everything, bounces]));
    }

    async fn a_subscriber_is_never_denied(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        store.add_endpoint(TENANT_B, true, &["message.bounced"]).await;
        for (tenant_id, event_type) in
            [(TENANT_A, "message.delivered"), (TENANT_A, "message.bounced"), (TENANT_B, "message.bounced")]
        {
            assert!(store.webhooks.may_have_subscribers(tenant_id, event_type), "{event_type}");
        }
    }

    async fn a_new_endpoint_is_noticed_after_the_list_was_loaded(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_B, 1).await;
        assert!(store.claim_webhooks().await.is_empty());
        if !store.is_postgres() {
            assert!(!store.webhooks.may_have_subscribers(TENANT_B, "message.delivered"));
            assert!(!store.webhooks.may_have_subscribers(Uuid::new_v4(), "message.delivered"));
        }

        assert!(store.webhooks.may_have_subscribers(TENANT_A, "message.delivered"));
        let added = store.add_endpoint(TENANT_B, true, &["message.delivered"]).await;
        assert!(store.webhooks.may_have_subscribers(TENANT_B, "message.delivered"));
        seed(&store, TENANT_B, 1).await;
        assert_eq!(only(store.claim_webhooks().await).endpoint_id, added);
    }

    async fn a_claim_respects_its_maximum_the_due_time_and_leases(store) {
        let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 3).await;
        store.clock.advance(5 * SECOND);
        let first = claim(&store, "d1", 2, store.now(), MINUTE).await;
        let second = claim(&store, "d2", 10, store.now(), MINUTE).await;
        assert_eq!((first.len(), second.len()), (2, 1));
        assert!(claim(&store, "d3", 10, store.now(), MINUTE).await.is_empty());
        for item in first.iter().chain(&second) {
            assert_eq!((item.endpoint_id, item.tenant_id, item.attempt), (endpoint, TENANT_A, 0));
            assert_eq!(item.event_type, "message.delivered");
            assert!(item.payload_json.contains(r#""to":"r"#));
            assert_eq!(item.created_at, START);
        }

        store.clock.advance(2 * MINUTE);
        let again = claim(&store, "d3", 10, store.now(), MINUTE).await;
        assert_eq!(again.len(), 3);
        assert!(again.windows(2).all(|pair| pair[0].next_attempt_at <= pair[1].next_attempt_at));
    }

    async fn a_claim_passes_over_busy_endpoints(store) {
        let busy = store.add_endpoint(TENANT_A, true, &["*"]).await;
        let free = store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 2).await;
        let claimed = store.webhooks.claim_except_for(&[busy], "d1", 10, store.now(), MINUTE).await;
        let claimed = claimed.expect("the outbox is readable");
        assert_eq!(claimed.iter().map(|item| item.endpoint_id).collect::<Vec<_>>(), [free, free]);
        let rest = claim(&store, "d2", 10, store.now(), MINUTE).await;
        assert_eq!(rest.iter().map(|item| item.endpoint_id).collect::<Vec<_>>(), [busy, busy]);
    }

    async fn only_its_owner_gives_a_claimed_item_back(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 2).await;
        let items = claim(&store, "d1", 10, store.now(), MINUTE).await;
        let give_back = async |owner, item_ids: &[Uuid]| {
            store.webhooks.give_back(owner, item_ids).await.expect("the outbox is writable");
        };
        give_back("d2", &[items[0].id]).await;
        give_back("d1", &[]).await;
        assert!(claim(&store, "d3", 10, store.now(), MINUTE).await.is_empty());
        give_back("d1", &[items[0].id]).await;
        let again = only(claim(&store, "d3", 10, store.now(), MINUTE).await);
        assert_eq!((again.id, again.attempt), (items[0].id, 0));
    }

    async fn a_failing_streak_keeps_its_start_until_it_ends(store) {
        let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
        let note_failure = async |at| {
            store.config.note_webhook_endpoint_failure(endpoint, at).await.expect("the endpoint is writable")
        };
        assert_eq!(note_failure(START).await, Some(START));
        assert_eq!(note_failure(START + HOUR).await, Some(START));
        store.config.end_webhook_endpoint_failure(endpoint).await.expect("the endpoint is writable");
        assert_eq!(note_failure(START + DAY).await, Some(START + DAY));
        let disabled = store.config.disable_webhook_endpoint(endpoint, "off", START + DAY).await;
        assert!(disabled.expect("the endpoint is writable"));
        assert_eq!(note_failure(START + 2 * DAY).await, None);
        let unknown = store.config.note_webhook_endpoint_failure(ids::new_id(), START).await;
        assert_eq!(unknown.expect("the endpoint is writable"), None);
    }

    async fn a_retry_counts_the_attempt_and_waits_for_its_time(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 1).await;
        let item = only(store.claim_webhooks().await);
        let retry_at = START + 5 * MINUTE;
        complete(&store, item.id, 503, WebhookAttemptResult::RetryAt(retry_at)).await;
        for now in [START, retry_at - SECOND] {
            assert!(store.claim_webhooks_at(now).await.is_empty());
        }

        let again = only(store.claim_webhooks_at(retry_at).await);
        assert_eq!((again.id, again.attempt, again.next_attempt_at), (item.id, 1, retry_at));
    }

    async fn finished_and_unknown_items_are_not_claimed_again(store) {
        let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
        complete(&store, ids::new_id(), 200, WebhookAttemptResult::Delivered).await;
        assert!(attempts(&store, TENANT_A, endpoint, 10).await.is_empty());
        seed(&store, TENANT_A, 2).await;
        let results = [WebhookAttemptResult::Delivered, WebhookAttemptResult::Failed];
        for (item, result) in store.claim_webhooks().await.into_iter().zip(results) {
            complete(&store, item.id, 200, result).await;
        }

        assert!(store.claim_webhooks_at(START + DAY).await.is_empty());
    }

    async fn the_attempt_log_lists_the_newest_first(store) {
        let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 1).await;
        for status_code in [500, 503, 200] {
            store.clock.advance(10 * SECOND);
            let item = only(store.claim_webhooks().await);
            let retry = WebhookAttemptResult::RetryAt(store.now());
            let result = if status_code == 200 { WebhookAttemptResult::Delivered } else { retry };
            complete(&store, item.id, status_code, result).await;
        }

        let log = attempts(&store, TENANT_A, endpoint, 10).await;
        let codes: Vec<Option<u16>> = log.iter().map(|attempt| attempt.status_code).collect();
        assert_eq!(codes, [Some(200), Some(503), Some(500)]);
        for attempt in &log {
            let status_code = attempt.status_code.expect("the endpoint answered");
            let expected = WebhookAttempt {
                event_type: Some("message.delivered".to_owned()),
                ..answered(attempt.outbox_id, attempt.at, status_code)
            };
            assert_eq!(attempt, &expected);
        }

        assert_eq!(attempts(&store, TENANT_A, endpoint, 1).await, log[..1]);
        assert!(attempts(&store, TENANT_B, endpoint, 10).await.is_empty());
        assert!(attempts(&store, TENANT_A, ids::new_id(), 10).await.is_empty());
    }

    async fn only_a_finished_item_of_the_tenant_is_replayed(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 1).await;
        let item = only(store.claim_webhooks().await);
        assert!(!replay(&store, TENANT_A, item.id).await);
        complete(&store, item.id, 410, WebhookAttemptResult::Failed).await;
        assert!(!replay(&store, TENANT_B, item.id).await);
        assert!(!replay(&store, TENANT_A, ids::new_id()).await);
        store.clock.advance(HOUR);
        assert!(replay(&store, TENANT_A, item.id).await);
        let again = only(store.claim_webhooks().await);
        assert_eq!((again.id, again.attempt, again.next_attempt_at), (item.id, 0, store.now()));
    }

    async fn finished_items_and_attempts_go_after_their_retention(store) {
        let store = with_retention(store, 7, 3).await;
        let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 2).await;
        let items = store.claim_webhooks().await;
        complete(&store, items[0].id, 200, WebhookAttemptResult::Delivered).await;
        store.clock.advance(4 * DAY);
        store.maintain().await;
        assert!(attempts(&store, TENANT_A, endpoint, 10).await.is_empty());
        assert!(replay(&store, TENANT_A, items[0].id).await);
        complete(&store, items[0].id, 200, WebhookAttemptResult::Delivered).await;
        store.clock.advance(8 * DAY);
        store.maintain().await;
        assert!(!replay(&store, TENANT_A, items[0].id).await);
        assert_eq!(only(store.claim_webhooks().await).id, items[1].id);
    }

    async fn the_attempt_log_names_the_event_while_its_item_is_kept(store) {
        let store = with_retention(store, 1, 5).await;
        let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 1).await;
        let test = draft("webhook.test");
        let queued = store.webhooks.enqueue_for_endpoint(TENANT_A, endpoint, &test, store.now()).await;
        assert!(queued.expect("the event is answered").is_some());
        for item in store.claim_webhooks().await {
            complete(&store, item.id, 200, WebhookAttemptResult::Delivered).await;
        }

        let types_of = async || {
            sorted(attempts(&store, TENANT_A, endpoint, 10).await.into_iter().map(|attempt| attempt.event_type))
        };
        assert_eq!(types_of().await, [Some("message.delivered".to_owned()), Some("webhook.test".to_owned())]);
        store.clock.advance(2 * DAY);
        store.maintain().await;
        assert_eq!(types_of().await, [None, None]);
    }

    async fn items_without_a_retention_limit_are_kept(store) {
        let store = with_retention(store, 0, 0).await;
        let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 1).await;
        let item = only(store.claim_webhooks().await);
        complete(&store, item.id, 200, WebhookAttemptResult::Delivered).await;
        store.clock.advance(3650 * DAY);
        store.maintain().await;
        assert_eq!(attempts(&store, TENANT_A, endpoint, 10).await.len(), 1);
        assert!(replay(&store, TENANT_A, item.id).await);
    }

    async fn a_failing_endpoint_is_retried_failed_replayed_and_cleaned_up(store) {
        let ladder = [0, 5, 300, 1800, 7200, 18_000, 36_000, 36_000].map(Duration::from_secs);
        let store = with_retention(store, 7, 3).await;
        let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 1).await;
        let mut item_id = Uuid::nil();
        for (attempt, wait) in ladder.iter().enumerate() {
            if attempt > 0 {
                store.clock.advance(*wait - SECOND);
                assert!(store.claim_webhooks().await.is_empty());
                store.clock.advance(SECOND);
            }

            let now = store.now();
            let racers = ["d1", "d2", "d3"].into_iter().map(|owner| claim(&store, owner, 100, now, 30 * SECOND));
            let item = only(together(racers).await.into_iter().flatten().collect());
            assert_eq!(item.attempt, attempt as i64);
            item_id = item.id;
            assert!(claim(&store, "other", 100, now + 29 * SECOND, 30 * SECOND).await.is_empty());
            if attempt == 3 {
                let crashed = only(claim(&store, "after-crash", 100, now + 30 * SECOND, 30 * SECOND).await);
                assert_eq!(crashed.attempt, attempt as i64);
            }

            let result = ladder
                .get(attempt + 1)
                .map_or(WebhookAttemptResult::Failed, |wait| WebhookAttemptResult::RetryAt(now + *wait));
            complete(&store, item.id, 503, result).await;
        }

        let seconds_of = |attempt: &WebhookAttempt| (attempt.at - START).whole_seconds();
        let times: Vec<i64> = attempts(&store, TENANT_A, endpoint, 100).await.iter().map(seconds_of).collect();
        assert_eq!(times, [99_305, 63_305, 27_305, 9305, 2105, 305, 5, 0]);
        assert!(store.claim_webhooks_at(store.now() + 2 * DAY).await.is_empty());

        store.clock.set_wall_clock(START + 3 * DAY + 6705 * SECOND);
        store.maintain().await;
        assert_eq!(store.rows_in("webhook_attempt").await, 4);
        assert!(replay(&store, TENANT_A, item_id).await);
        assert_eq!(only(store.claim_webhooks().await).attempt, 0);
        complete(&store, item_id, 200, WebhookAttemptResult::Delivered).await;
        store.clock.advance(7 * DAY);
        store.maintain().await;
        assert_eq!(store.rows_in("webhook_outbox").await, 1);
        store.clock.advance(SECOND);
        store.maintain().await;
        assert_eq!(store.rows_in("webhook_outbox").await, 0);
        assert!(!replay(&store, TENANT_A, item_id).await);
        assert!(attempts(&store, TENANT_A, endpoint, 100).await.is_empty());
    }

    async fn waiting_and_leased_items_survive_cleanup(store) {
        let store = with_retention(store, 3, 2).await;
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 3).await;
        let items = claim(&store, "dispatcher", 100, START, 30 * DAY).await;
        let retry_at = START + 20 * DAY;
        complete(&store, items[0].id, 503, WebhookAttemptResult::RetryAt(retry_at)).await;
        complete(&store, items[2].id, 200, WebhookAttemptResult::Delivered).await;
        for _ in 0..15 {
            store.clock.advance(DAY);
            store.maintain().await;
            assert!(store.claim_webhooks().await.is_empty());
        }

        assert_eq!((store.rows_in("webhook_outbox").await, store.rows_in("webhook_attempt").await), (2, 0));
        assert!(store.claim_webhooks_at(retry_at - SECOND).await.is_empty());
        let retried = only(store.claim_webhooks_at(retry_at).await);
        assert_eq!((retried.id, retried.attempt), (items[0].id, 1));
        complete(&store, retried.id, 200, WebhookAttemptResult::Delivered).await;
        assert_eq!(only(store.claim_webhooks_at(START + 30 * DAY).await).id, items[1].id);
    }

    async fn concurrent_dispatchers_never_work_on_the_same_item(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        seed(&store, TENANT_A, 60).await;
        let workers = [("w1", 1), ("w2", 3), ("w3", 5), ("w4", 8)];
        let finished = together(workers.into_iter().map(|(owner, max)| {
            let store = &store;
            async move {
                let mut finished = Vec::new();
                loop {
                    let batch = claim(store, owner, max, START, 5 * MINUTE).await;
                    if batch.is_empty() {
                        return finished;
                    }

                    for item in batch {
                        complete(store, item.id, 200, WebhookAttemptResult::Delivered).await;
                        finished.push(item.id);
                    }
                }
            }
        }))
        .await;
        let mut finished = sorted(finished.into_iter().flatten());
        assert_eq!(finished.len(), 60);
        finished.dedup();
        assert_eq!(finished.len(), 60);
        assert!(store.claim_webhooks_at(START + DAY).await.is_empty());
    }
}
