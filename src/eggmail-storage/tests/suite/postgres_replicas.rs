use std::time::Duration;

use eggmail_storage::records::{
    AcceptedMessage, ClaimedDelivery, CounterScope, CounterWindow, DeliveryOutcome, InboundActionKind,
    InboundClaimLimits, IntakeResult, MessageEventType, StatCounter, StatKey,
};
use eggmail_storage::{Storage, instants};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::configuration::tenant;
use crate::harness::{Claim, HOUR, MINUTE, START, TENANT_A, TENANT_B, count, draft, key, only, sorted, together};
use crate::inbound::{add_receiving_domain, inbound};
use crate::postgres_support::{database, report_of, value};
use crate::runtime_state::counter;

const SECOND: Duration = Duration::from_secs(1);

async fn claim_everything(storage: &Storage, owner: String, now: OffsetDateTime) -> Vec<Vec<Uuid>> {
    let mut batches = Vec::new();
    loop {
        let claimed = storage.queue.claim(&owner, 17, now, 5 * MINUTE).await.expect("deliveries are claimed");
        if claimed.is_empty() {
            return batches;
        }

        batches.push(claimed.iter().map(|delivery| delivery.delivery_id).collect());
    }
}

async fn dispatch_everything(storage: &Storage, owner: String, now: OffsetDateTime) -> Vec<Uuid> {
    let mut claimed = Vec::new();
    loop {
        let items = storage.webhooks.claim(&owner, 3, now, MINUTE).await.expect("the outbox is readable");
        if items.is_empty() {
            return claimed;
        }

        claimed.extend(items.iter().map(|item| item.id));
    }
}

async fn run_every_action(
    storage: &Storage,
    owner: &str,
    now: OffsetDateTime,
    max_per_tenant: Option<usize>,
) -> Vec<Uuid> {
    let limits = InboundClaimLimits { max_per_tenant, ..InboundClaimLimits::default() };
    let mut run = Vec::new();
    loop {
        let claimed = storage.inbound.claim_actions(owner, 6, now, 5 * MINUTE, &limits).await;
        let claimed = claimed.expect("actions are claimed");
        if claimed.is_empty() {
            return run;
        }

        for tenant_id in [TENANT_A, TENANT_B] {
            let of_tenant = claimed.iter().filter(|action| action.message.tenant_id == tenant_id).count();
            assert!(of_tenant <= max_per_tenant.unwrap_or(usize::MAX), "{of_tenant} actions of one tenant");
        }

        run.extend(claimed.iter().map(|action| action.message.id));
    }
}

fn ids_of(claimed: &[ClaimedDelivery]) -> Vec<Uuid> {
    sorted(claimed.iter().map(|delivery| delivery.delivery_id))
}

on_postgres_store! {
    async fn workers_of_several_replicas_never_claim_the_same_delivery(store) {
        let (second, third) = (store.open_another(|_| {}).await, store.open_another(|_| {}).await);
        let replicas = [&store.storage, &second, &third];
        let messages: Vec<AcceptedMessage> = (0..150_u64)
            .map(|number| {
                let recipients: Vec<String> = (0..8).map(|index| format!("r{number}x{index}@example.org")).collect();
                let recipients: Vec<&str> = recipients.iter().map(String::as_str).collect();
                let received_at = START + Duration::from_millis(number);
                AcceptedMessage { raw: store.raw(128), ..store.message_at(received_at, &recipients) }
            })
            .collect();
        let numbered = messages.iter().enumerate();
        let accepted =
            together(numbered.map(|(number, message)| replicas[number % 3].queue.accept(message.clone()))).await;
        assert!(accepted.iter().all(|result| result.as_ref().is_ok_and(IntakeResult::is_accepted)));

        store.clock.advance(MINUTE);
        let workers = (0..12).map(|worker| {
            claim_everything(replicas[worker % 3], format!("worker-{worker}"), store.now())
        });
        let batches: Vec<Vec<Uuid>> = together(workers).await.into_iter().flatten().collect();
        assert!(batches.len() > 12, "{} claims shared the work", batches.len());
        let recipients = messages.iter().flat_map(|message| &message.recipients);
        assert_eq!(sorted(batches.into_iter().flatten()), sorted(recipients.map(|recipient| recipient.delivery_id)));
        second.close().await;
        third.close().await;
    }

    async fn a_claim_skips_rows_another_session_has_locked(store) {
        store.accept_to(&["a@example.org", "b@example.org", "c@example.org"]).await;
        let holder = database(&store).connect().await;
        holder
            .batch_execute("BEGIN; SELECT id FROM delivery_queue ORDER BY due_at, id LIMIT 1 FOR UPDATE")
            .await
            .expect("the row is locked");
        let claimed = tokio::time::timeout(MINUTE, store.claim()).await.expect("the claim does not wait");
        assert_eq!(claimed.len(), 2);
        holder.batch_execute("ROLLBACK").await.expect("the row is free");
        assert_eq!(store.claim_as("worker-2").await.len(), 1);
    }

    async fn dispatchers_of_several_replicas_never_claim_the_same_webhook(store) {
        let (second, third) = (store.open_another(|_| {}).await, store.open_another(|_| {}).await);
        let replicas = [&store.storage, &second, &third];
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        for _ in 0..40 {
            let event = draft("message.delivered");
            assert_eq!(store.webhooks.enqueue(TENANT_A, &event, store.now()).await.expect("the event is queued"), 1);
        }

        store.clock.advance(SECOND);
        let dispatchers = (0..9).map(|number| {
            dispatch_everything(replicas[number % 3], format!("dispatcher-{number}"), store.now())
        });
        let mut claimed = sorted(together(dispatchers).await.into_iter().flatten());
        assert_eq!(claimed.len(), 40);
        claimed.dedup();
        assert_eq!(claimed.len(), 40);
        second.close().await;
        third.close().await;
    }

    async fn an_attempt_reported_by_two_replicas_at_once_counts_once(store) {
        let other = store.open_another(|_| {}).await;
        let message = store.accept_to(&["a@example.org", "b@example.org"]).await;
        let claimed = store.claim().await;
        let attempt = store.attempt(&claimed[0], DeliveryOutcome::Delivered);
        let (first, second) =
            tokio::join!(store.queue.record_attempt(attempt.clone()), other.queue.record_attempt(attempt));
        first.and(second).expect("both reports are answered");
        assert!(store.raw_of(message.message_id).await.is_some());

        store.record(&claimed[1], DeliveryOutcome::Delivered).await;
        assert!(store.raw_of(message.message_id).await.is_none());
        let events = store.event_types(message.message_id).await;
        assert_eq!(events.iter().filter(|event| **event == MessageEventType::Delivered).count(), 2);
        other.close().await;
    }

    async fn concurrent_reports_of_one_message_end_in_the_right_status(store) {
        let other = store.open_another(|_| {}).await;
        let recipients: Vec<String> = (0..12).map(|number| format!("u{number}@example.org")).collect();
        let recipients: Vec<&str> = recipients.iter().map(String::as_str).collect();
        let message = store.accept(AcceptedMessage { retain_raw: true, ..store.message_to(&recipients) }).await;
        let claimed = store.claim().await;
        assert_eq!(claimed.len(), 12);
        let reports = claimed.iter().enumerate().map(|(number, delivery)| {
            let replica = if number % 2 == 0 { &store.storage } else { &other };
            replica.queue.record_attempt(store.attempt(delivery, DeliveryOutcome::Delivered))
        });
        for recorded in together(reports).await {
            recorded.expect("the attempt is recorded");
        }

        let detail = store.detail(message.message_id).await.expect("the message is recorded");
        assert_eq!((detail.summary.status.as_str(), detail.raw_retained), ("delivered", true));
        assert!(store.raw_of(message.message_id).await.is_none());
        assert_eq!(store.events(message.message_id).await.len(), 13);
        other.close().await;
    }

    async fn counters_of_several_replicas_add_up(store) {
        let other = store.open_another(|_| {}).await;
        let key = StatKey {
            hour_start: instants::hour_start(START),
            tenant_id: TENANT_A,
            sending_domain: "s.example".to_owned(),
            recipient_domain: "a.example".to_owned(),
        };
        let add_and_flush = |replica: &Storage| {
            let (statistics, key) = (replica.statistics.clone(), key.clone());
            async move {
                for number in 0..50 {
                    statistics.add(key.clone(), StatCounter::Accepted, 1);
                    if number % 10 == 0 {
                        statistics.flush().await.expect("the counters are saved");
                    }
                }

                statistics.flush().await.expect("the counters are saved");
            }
        };
        together([&store.storage, &other, &store.storage, &other].into_iter().map(add_and_flush)).await;
        assert_eq!(count(&store.hourly(Some(TENANT_A)).await, StatCounter::Accepted), 200);
        other.close().await;
    }

    async fn sending_counters_of_several_replicas_add_up(store) {
        let other = store.open_another(|_| {}).await;
        let (hour, day) = (START.unix_timestamp() / 3600, START.unix_timestamp() / 86_400);
        let add = |replica: &Storage, amount: i64| {
            let config = replica.config.clone();
            async move {
                for _ in 0..25 {
                    let changes = [
                        counter(CounterScope::Global, CounterWindow::Hour, hour, amount),
                        counter(CounterScope::SendingDomain, CounterWindow::Day, day, 1),
                    ];
                    config.add_sending_counters(&changes, hour - 1, day - 1).await.expect("the counters are saved");
                }
            }
        };
        tokio::join!(add(&store.storage, 2), add(&other, 3), add(&store.storage, 5), add(&other, 7));
        let counters = store.config.sending_counters(hour, day).await.expect("the counters are readable");
        for (scope, expected) in [(CounterScope::Global, 25 * 17), (CounterScope::SendingDomain, 25 * 4)] {
            let of_scope = counters.iter().filter(|counter| counter.scope == scope);
            assert_eq!(of_scope.map(|counter| counter.count).collect::<Vec<_>>(), [expected]);
        }

        other.close().await;
    }

    async fn a_lease_goes_to_exactly_one_of_two_replicas(store) {
        let other = store.open_another(|_| {}).await;
        for round in 0..10 {
            let name = format!("renewal-{round}");
            let (first, second) = tokio::join!(
                store.config.acquire_lease(&name, "node-a", MINUTE, store.now()),
                other.config.acquire_lease(&name, "node-b", MINUTE, store.now())
            );
            let holders = [first, second].map(|lease| lease.expect("the lease is decided"));
            assert_eq!(holders.iter().flatten().count(), 1, "{name}");
        }

        other.close().await;
    }

    async fn an_idempotency_key_used_on_several_replicas_accepts_one_message(store) {
        let (second, third) = (store.open_another(|_| {}).await, store.open_another(|_| {}).await);
        let replicas = [&store.storage, &second, &third];
        let accepted = together((0..24).map(|number| {
            let message = AcceptedMessage { idempotency: key("same-key"), ..store.message() };
            replicas[number % 3].queue.accept(message)
        }))
        .await;
        let accepted = accepted.into_iter().map(|result| result.expect("the message is answered"));
        assert_eq!(accepted.filter(IntakeResult::is_accepted).count(), 1);
        store.claim_one().await;
        second.close().await;
        third.close().await;
    }

    async fn runners_of_two_replicas_never_claim_the_same_action(store) {
        let other = store.open_another(|_| {}).await;
        let of_a = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let of_b = add_receiving_domain(&store, TENANT_B, "b.example").await;
        for number in 0..40_u32 {
            let received_at = START - 80 * SECOND + number * SECOND;
            let drafts = [&of_a, &of_b].map(|domain| inbound(&store, domain, InboundActionKind::Webhook, received_at));
            store.inbound.accept(drafts.to_vec()).await.expect("the messages are accepted");
        }

        for (max_per_tenant, now) in [(None, START), (Some(3), START + HOUR)] {
            let runners = [(&store.storage, "a-1"), (&other, "b-1"), (&store.storage, "a-2"), (&other, "b-2")];
            let runs = runners.into_iter().map(|(replica, owner)| {
                run_every_action(replica, owner, now, max_per_tenant)
            });
            let mut claimed = sorted(together(runs).await.into_iter().flatten());
            assert_eq!(claimed.len(), 80, "at most {max_per_tenant:?} per tenant");
            claimed.dedup();
            assert_eq!(claimed.len(), 80);
        }

        other.close().await;
    }

    async fn the_leases_of_a_dead_process_end_only_when_they_are_due(store) {
        store.accept_to(&["a@example.org", "b@example.org"]).await;
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let received = inbound(&store, &domain, InboundActionKind::Webhook, START);
        store.inbound.accept(vec![received.clone()]).await.expect("the message is accepted");
        let lease = 2 * MINUTE;
        let claimed = ids_of(&store.claim_with(Claim { owner: "dead-worker", lease, ..Claim::default() }).await);
        assert_eq!(claimed.len(), 2);
        let limits = InboundClaimLimits::default();
        let action = store.inbound.claim_actions("dead-worker", 5, START, lease, &limits).await;
        assert_eq!(action.expect("actions are claimed").len(), 1);

        let store = store.kill().await;
        assert!(store.claim_as("worker-2").await.is_empty());
        assert_eq!(store.queue_statistics().await.leased, 2);
        let action = store.inbound.claim_actions("worker-2", 5, START + MINUTE, MINUTE, &limits).await;
        assert!(action.expect("actions are claimed").is_empty());

        store.clock.advance(3 * MINUTE);
        let again = store.claim_as("worker-2").await;
        assert_eq!(ids_of(&again), claimed);
        assert!(again.iter().all(|delivery| delivery.attempt == 0));
        let action = store.inbound.claim_actions("worker-2", 5, store.now(), MINUTE, &limits).await;
        assert_eq!(only(action.expect("actions are claimed")).message.id, received.id);
    }

    async fn maintenance_clears_the_owners_of_expired_leases(store) {
        let client = database(&store).connect().await;
        let owned = "SELECT count(*) FROM delivery_queue WHERE lease_owner IS NOT NULL";
        store.accept(store.message()).await;
        store.claim_as("gone").await;
        assert_eq!(value::<i64>(&client, owned).await, 1);
        assert_eq!(report_of(&store.maintain().await, "queue.leases").rows, 0);
        store.clock.advance(2 * MINUTE);
        assert_eq!(report_of(&store.maintain().await, "queue.leases").rows, 1);
        assert_eq!(value::<i64>(&client, owned).await, 0);
    }

    async fn a_starting_replica_leaves_live_leases_alone(store) {
        store.accept(store.message()).await;
        let claimed = store.claim_one().await;
        let other = store.open_another(|_| {}).await;
        assert!(claim_everything(&other, "other".to_owned(), store.now()).await.is_empty());
        let until = store.now() + 20 * MINUTE;
        let extended = store.queue.extend_leases(&[claimed.delivery_id], "worker-1", until).await;
        assert_eq!(extended.expect("the lease is extended"), 1);
        other.close().await;
    }

    async fn a_burst_of_configuration_reads_does_not_stop_a_claim(store) {
        store.config.upsert_tenant(&tenant(TENANT_A, "Acme")).await.expect("the tenant is saved");
        store.accept(store.message()).await;
        let addresses: Vec<String> = (0..300).map(|number| format!("x{number}@example.org")).collect();
        let reads = together(addresses.iter().map(|address| store.config.is_suppressed(TENANT_A, address)));
        let (reads, claimed) = tokio::join!(reads, store.claim());
        assert!(reads.iter().all(|read| matches!(read, Ok(false))));
        assert_eq!(claimed.len(), 1);
    }
}
