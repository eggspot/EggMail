use std::collections::BTreeSet;
use std::ops::AsyncFn;
use std::time::Duration;

use eggmail_core::{BoxFuture, futures};
use eggmail_storage::StorageError;
use eggmail_storage::instants;
use eggmail_storage::records::{
    AcceptedMessage, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, InboundActionKind, InboundClaimLimits,
    InboundMessageQuery, MessageEventType, MessageQuery, StatCounter, StatKey, StatPeriod, WebhookEventDraft,
};
use eggmail_testkit::{Random, TcpProxy, accelerated};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::configuration::tenant;
use crate::harness::{Claim, DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, count, draft};
use crate::inbound::{add_receiving_domain, inbound};
use crate::postgres_support::database;

const SEED: u64 = 31_337;
const CYCLES: usize = 24;
const EVERYTHING: usize = 100_000;
const LEASE: Duration = Duration::from_secs(5 * 60);
const LONG_LIFETIME: Duration = Duration::from_secs(400 * 24 * 60 * 60);
const TRACE_LINES: usize = 60;
const FEWEST_INTERRUPTIONS: usize = 3;

type Operation<'a> = (&'static str, BoxFuture<'a, Result<(), StorageError>>);

async fn behind_proxy(store: TestStore) -> (TestStore, TcpProxy) {
    let proxy = TcpProxy::start(database(&store).host_and_port()).await;
    let port = proxy.port().to_string();
    let changes = [("host", "127.0.0.1"), ("port", port.as_str()), ("timeout", "30")];
    let through_proxy = database(&store).connection_string_with(&changes);
    let store = store.reopen_with(|options| options.postgres.owner_connection_string = Some(through_proxy)).await;
    (store, proxy)
}

on_postgres_store! {
    async fn every_operation_reports_an_outage_and_works_again_afterwards(store) {
        let (store, mut proxy) = behind_proxy(store).await;
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let received = inbound(&store, &domain, InboundActionKind::Store, store.now());
        let received_id = received.id;
        let message = store.accept_to(&["a@example.org", "b@example.org"]).await.message_id;
        let claimed = store.claim_with(Claim { max: 1, ..Claim::default() }).await;
        let key = StatKey {
            hour_start: instants::hour_start(START),
            tenant_id: TENANT_A,
            sending_domain: "s.example".to_owned(),
            recipient_domain: "a.example".to_owned(),
        };
        store.statistics.add(key, StatCounter::Accepted, 5);

        proxy.cut().await;
        let (now, storage) = (store.now(), &store.storage);
        let delivery = &claimed[0];
        let attempt = store.attempt(delivery, DeliveryOutcome::Delivered);
        let (messages, inbox) = (MessageQuery::default(), InboundMessageQuery::of_tenant(TENANT_A));
        let (other_tenant, limits) = (tenant(TENANT_B, "Beta"), InboundClaimLimits::default());
        let refused: Vec<Operation<'_>> = vec![
            ("accept", Box::pin(async { storage.queue.accept(store.message()).await.map(drop) })),
            ("claim", Box::pin(async { storage.queue.claim("w", 5, now, MINUTE).await.map(drop) })),
            ("raw", Box::pin(async { storage.queue.raw(message).await.map(drop) })),
            ("report", Box::pin(async { storage.queue.record_attempt(attempt).await })),
            ("extend", Box::pin(async {
                storage.queue.extend_leases(&[delivery.delivery_id], "worker-1", now).await.map(drop)
            })),
            ("queue statistics", Box::pin(async { storage.queue.statistics().await.map(drop) })),
            ("release", Box::pin(async { storage.queue.release_owned_leases("worker-1").await.map(drop) })),
            ("search", Box::pin(async { storage.history.search(&messages).await.map(drop) })),
            ("message", Box::pin(async { storage.history.message(TENANT_A, message).await.map(drop) })),
            ("webhooks", Box::pin(async { storage.webhooks.claim("d", 5, now, MINUTE).await.map(drop) })),
            ("statistics", Box::pin(async {
                storage.statistics.query(None, START, START + DAY, StatPeriod::Hour).await.map(drop)
            })),
            ("flush", Box::pin(async { storage.statistics.flush().await })),
            ("maintenance", Box::pin(async { storage.maintenance.run(now).await.map(drop) })),
            ("tenants", Box::pin(async { storage.config.tenants().await.map(drop) })),
            ("save a tenant", Box::pin(async { storage.config.upsert_tenant(&other_tenant).await })),
            ("receive", Box::pin(async { storage.inbound.accept(vec![received]).await })),
            ("inbound search", Box::pin(async { storage.inbound.search(&inbox).await.map(drop) })),
            ("inbound raw", Box::pin(async { storage.inbound.raw(TENANT_A, received_id).await.map(drop) })),
            ("actions", Box::pin(async {
                storage.inbound.claim_actions("w", 5, now, MINUTE, &limits).await.map(drop)
            })),
            ("usage", Box::pin(async { storage.inbound.usage(None, None).await.map(drop) })),
            ("domains", Box::pin(async { storage.config.receiving_domains(START).await.map(drop) })),
        ];
        let (names, operations): (Vec<&str>, Vec<_>) = refused.into_iter().unzip();
        for (name, result) in names.into_iter().zip(futures::join_all(operations).await) {
            let error = result.expect_err(name);
            assert!(error.is_unavailable(), "{name}: {error:?}");
        }

        let health = store.health().await;
        assert!(!health.is_ready);
        assert!(health.warnings.iter().any(|warning| warning == "postgres_unavailable"));

        proxy.restore().await;
        store.record(delivery, DeliveryOutcome::Delivered).await;
        assert_eq!(count(&store.hourly(Some(TENANT_A)).await, StatCounter::Accepted), 2 + 5);
        assert!(store.health().await.is_ready);
        assert_eq!(store.claim_as("after").await.len(), 1);
        store.close().await;
        proxy.cut().await;
    }

    async fn a_start_against_an_unreachable_server_is_an_outage(store) {
        let unreachable = [("host", "127.0.0.1"), ("port", "1"), ("timeout", "10")];
        let connection = database(&store).connection_string_with(&unreachable);
        let started = store
            .try_open_another(|options| options.postgres.owner_connection_string = Some(connection))
            .await;
        assert!(started.err().is_some_and(|error| error.is_unavailable()));
    }

    async fn a_connection_lost_at_any_moment_leaves_nothing_half_done(store) {
        let seed = accelerated::seed(SEED);
        let (store, proxy) = behind_proxy(store).await;
        let mut outages = OutageLoop::new(store, proxy, seed);
        outages.run(accelerated::scaled(CYCLES)).await;
    }
}

struct Delivery {
    id: Uuid,
    message_id: Uuid,
    address: String,
    is_final: bool,
    claim: Option<ClaimedDelivery>,
}

enum Interrupted {
    Accept(AcceptedMessage),
    Report { position: usize, attempt: DeliveryAttempt },
    Claim,
    Flush,
    Maintenance,
}

struct OutageLoop {
    store: Option<TestStore>,
    proxy: TcpProxy,
    random: Random,
    seed: u64,
    cycle: usize,
    trace: Vec<String>,
    deliveries: Vec<Delivery>,
    expected_events: BTreeSet<Uuid>,
    accepted: i64,
    not_flushed: i64,
    maybe_lost: i64,
    maybe_counted_twice: i64,
    applied_in_doubt: usize,
    not_applied: usize,
}

impl OutageLoop {
    fn new(store: TestStore, proxy: TcpProxy, seed: u64) -> Self {
        Self {
            store: Some(store),
            proxy,
            random: Random::new(seed),
            seed,
            cycle: 0,
            trace: Vec::new(),
            deliveries: Vec::new(),
            expected_events: BTreeSet::new(),
            accepted: 0,
            not_flushed: 0,
            maybe_lost: 0,
            maybe_counted_twice: 0,
            applied_in_doubt: 0,
            not_applied: 0,
        }
    }

    fn store(&self) -> &TestStore {
        self.store.as_ref().expect("the store is open")
    }

    fn note(&mut self, text: impl AsRef<str>) {
        let line = format!("#{} {} {}", self.cycle, self.store().now(), text.as_ref());
        self.trace.push(line);
    }

    fn check(&self, is_right: bool, message: impl FnOnce() -> String) {
        if is_right {
            return;
        }

        let recent = self.trace[self.trace.len().saturating_sub(TRACE_LINES)..].join("\n  ");
        panic!(
            "cycle {} of seed {} (replay with EGGMAIL_ACCEL_SEED={}): {}\n  {recent}",
            self.cycle,
            self.seed,
            self.seed,
            message()
        );
    }

    fn open_deliveries(&self) -> BTreeSet<Uuid> {
        self.deliveries.iter().filter(|delivery| !delivery.is_final).map(|delivery| delivery.id).collect()
    }

    async fn run(&mut self, cycles: usize) {
        self.store().add_endpoint(TENANT_A, true, &["*"]).await;
        for cycle in 0..cycles {
            self.cycle = cycle;
            self.send_normally().await;
            let interrupted = self.choose_operation();
            let failure = self.interrupt(&interrupted).await;
            self.check_that_everything_is_refused().await;
            let outage = if self.random.chance(2) { HOUR } else { 10 * MINUTE };
            self.store().clock.advance(outage);
            self.proxy.restore().await;
            if self.random.chance(2) {
                let store = self.store.take().expect("the store is open");
                self.store = Some(store.reopen().await);
                self.note("the store is opened again");
            }

            self.settle(interrupted, failure).await;
            self.check_queue().await;
            self.check_outbox().await;
        }

        self.finish().await;
    }

    fn message(&mut self) -> AcceptedMessage {
        let recipients: Vec<String> = (0..self.random.in_range(1..4))
            .map(|number| format!("u{number}@dest{}.example", self.random.below(3)))
            .collect();
        let recipients: Vec<&str> = recipients.iter().map(String::as_str).collect();
        AcceptedMessage { expires_at: START + LONG_LIFETIME, ..self.store().message_to(&recipients) }
    }

    fn remember(&mut self, message: &AcceptedMessage) {
        for recipient in &message.recipients {
            self.deliveries.push(Delivery {
                id: recipient.delivery_id,
                message_id: message.message_id,
                address: recipient.address.as_str().to_owned(),
                is_final: false,
                claim: None,
            });
        }

        let recipients = i64::try_from(message.recipients.len()).expect("few recipients");
        self.accepted += recipients;
        self.not_flushed += recipients;
    }

    async fn send_normally(&mut self) {
        for _ in 0..self.random.in_range(1..4) {
            let message = self.message();
            self.note(format!("accept {} for {}", message.message_id, message.recipients.len()));
            let message = self.store().accept(message).await;
            self.remember(&message);
        }

        self.store().clock.advance(6 * MINUTE);
        self.check_queue().await;
        for position in 0..self.deliveries.len() {
            if !self.deliveries[position].is_final && self.random.below(10) < 4 {
                let attempt = self.report(position, DeliveryOutcome::Delivered);
                self.store().record_attempt(attempt.clone()).await;
                self.apply_report(position, &attempt);
            }
        }
    }

    fn report(&self, position: usize, outcome: DeliveryOutcome) -> DeliveryAttempt {
        let claim = self.deliveries[position].claim.as_ref().expect("an open delivery was claimed");
        DeliveryAttempt { webhook_events: vec![draft("message.reported")], ..self.store().attempt(claim, outcome) }
    }

    fn apply_report(&mut self, position: usize, attempt: &DeliveryAttempt) {
        self.expected_events.extend(attempt.webhook_events.iter().map(|event: &WebhookEventDraft| event.event_id));
        self.deliveries[position].is_final = attempt.outcome == DeliveryOutcome::Delivered;
    }

    fn choose_operation(&mut self) -> Interrupted {
        let open: Vec<usize> =
            (0..self.deliveries.len()).filter(|position| !self.deliveries[*position].is_final).collect();
        let kind = if open.is_empty() { 0 } else { self.random.below(6) };
        match kind {
            0 => Interrupted::Accept(self.message()),
            1 | 2 => {
                let position = *self.random.pick(&open);
                let next_attempt_at = self.store().now() + MINUTE;
                let deferred = DeliveryOutcome::Deferred { next_attempt_at };
                let outcome = if kind == 1 { DeliveryOutcome::Delivered } else { deferred };
                Interrupted::Report { position, attempt: self.report(position, outcome) }
            }
            3 => Interrupted::Claim,
            4 => Interrupted::Flush,
            _ => Interrupted::Maintenance,
        }
    }

    async fn interrupt(&mut self, interrupted: &Interrupted) -> Option<StorageError> {
        let (yields, pause) = if self.random.chance(2) {
            (self.random.below(200), Duration::ZERO)
        } else {
            (0, Duration::from_millis(self.random.below(8) as u64))
        };
        let name = match interrupted {
            Interrupted::Accept(message) => format!("accept {}", message.message_id),
            Interrupted::Report { attempt, .. } => format!("report {} {:?}", attempt.delivery_id, attempt.outcome),
            Interrupted::Claim => "claim".to_owned(),
            Interrupted::Flush => "flush".to_owned(),
            Interrupted::Maintenance => "maintenance".to_owned(),
        };
        self.note(format!("interrupt {name} after {yields} yields and {pause:?}"));
        let (store, proxy) = (self.store.as_ref().expect("the store is open"), &mut self.proxy);
        let (result, ()) = tokio::join!(perform(store, interrupted), async {
            for _ in 0..yields {
                tokio::task::yield_now().await;
            }

            if !pause.is_zero() {
                tokio::time::sleep(pause).await;
            }

            proxy.cut().await;
        });
        let failure = result.err();
        self.note(
            failure.as_ref().map_or("it finished before the cut".to_owned(), |error| format!("it failed: {error}")),
        );
        self.check(failure.as_ref().is_none_or(StorageError::is_unavailable), || {
            format!("a lost connection is reported as {failure:?}")
        });
        failure
    }

    async fn check_that_everything_is_refused(&self) {
        let store = self.store();
        let (accepted, claimed, tenants) = tokio::join!(
            store.queue.accept(store.message()),
            store.queue.claim("w", 5, store.now(), MINUTE),
            store.config.tenants()
        );
        for error in [accepted.err(), claimed.err(), tenants.err()] {
            self.check(error.as_ref().is_some_and(StorageError::is_unavailable), || {
                format!("an operation during the outage ended with {error:?}")
            });
        }
    }

    async fn settle(&mut self, interrupted: Interrupted, failure: Option<StorageError>) {
        let has_failed = failure.is_some();
        self.store().clock.advance(6 * MINUTE);
        match interrupted {
            Interrupted::Accept(message) => {
                let store = self.store();
                let is_stored = again(async || store.queue.raw(message.message_id).await).await.is_some();
                self.check(is_stored || has_failed, || "an accepted message is gone".to_owned());
                if is_stored {
                    let detail = again(async || store.history.message(TENANT_A, message.message_id).await).await;
                    let recorded = detail.map(|detail| detail.recipients.len());
                    self.check(recorded == Some(message.recipients.len()), || {
                        format!("history has {recorded:?} of {} recipients", message.recipients.len())
                    });
                    self.remember(&message);
                    if has_failed {
                        self.maybe_lost += i64::try_from(message.recipients.len()).expect("few recipients");
                    }
                }

                self.count_doubt(has_failed, is_stored);
            }
            Interrupted::Report { position, attempt } => {
                let is_applied = self.count_reports(position, attempt.outcome).await == 1;
                self.check(is_applied || has_failed, || "a recorded report is gone".to_owned());
                if is_applied {
                    self.apply_report(position, &attempt);
                }

                self.count_doubt(has_failed, is_applied);
            }
            Interrupted::Claim => {}
            Interrupted::Flush | Interrupted::Maintenance if has_failed => {
                self.maybe_counted_twice += self.not_flushed;
            }
            Interrupted::Flush | Interrupted::Maintenance => self.not_flushed = 0,
        }
    }

    fn count_doubt(&mut self, has_failed: bool, is_applied: bool) {
        self.applied_in_doubt += usize::from(has_failed && is_applied);
        self.not_applied += usize::from(!is_applied);
    }

    async fn count_reports(&self, position: usize, outcome: DeliveryOutcome) -> usize {
        let Delivery { message_id, address, .. } = &self.deliveries[position];
        let wanted = match outcome {
            DeliveryOutcome::Delivered => MessageEventType::Delivered,
            _ => MessageEventType::Deferred,
        };
        let store = self.store();
        let events = again(async || store.history.events(TENANT_A, *message_id).await).await;
        let now = instants::normalize(self.reported_at(position));
        let of_report = events
            .iter()
            .filter(|event| event.event_type == wanted && event.recipient.as_ref() == Some(address) && event.at == now);
        let count = of_report.count();
        self.check(count <= 1, || format!("one report has {count} events"));
        count
    }

    fn reported_at(&self, position: usize) -> OffsetDateTime {
        let claim = self.deliveries[position].claim.as_ref().expect("a reported delivery was claimed");
        claim.lease_until - LEASE
    }

    async fn check_queue(&mut self) {
        self.store().clock.advance(6 * MINUTE);
        let now = self.store().now();
        let store = self.store();
        let claimed = again(async || store.queue.claim("worker-1", EVERYTHING, now, LEASE).await).await;
        let claimable: BTreeSet<Uuid> = claimed.iter().map(|delivery| delivery.delivery_id).collect();
        let open = self.open_deliveries();
        self.check(claimable.len() == claimed.len() && claimable == open, || {
            format!("{} deliveries can be claimed and {} are open", claimed.len(), open.len())
        });
        for claim in claimed {
            let delivery = self.deliveries.iter_mut().find(|delivery| delivery.id == claim.delivery_id);
            delivery.expect("a claimed delivery is known").claim = Some(claim);
        }
    }

    async fn check_outbox(&mut self) {
        let store = self.store();
        let now = store.now();
        let waiting = again(async || store.webhooks.claim("dispatcher", EVERYTHING, now, MINUTE).await).await;
        let events: BTreeSet<Uuid> = waiting.iter().map(|item| item.event_id).collect();
        self.check(events.len() == waiting.len() && events == self.expected_events, || {
            format!("{} webhook events wait instead of {}", waiting.len(), self.expected_events.len())
        });
    }

    async fn finish(&mut self) {
        self.check_queue().await;
        for position in 0..self.deliveries.len() {
            if !self.deliveries[position].is_final {
                let attempt = self.report(position, DeliveryOutcome::Delivered);
                self.store().record_attempt(attempt).await;
            }
        }

        let left = self.store().queue_statistics().await;
        self.check((left.queued, left.leased, left.deferred) == (0, 0, 0), || format!("the queue has {left:?}"));
        self.store().flush().await;
        let until = self.store().now() + DAY;
        let rows = self.store().statistics.query(None, START - DAY, until, StatPeriod::Hour).await;
        let counted = count(&rows.expect("the statistics are readable"), StatCounter::Accepted);
        let possible = self.accepted - self.maybe_lost..=self.accepted + self.maybe_counted_twice;
        self.check(possible.contains(&counted), || format!("{counted} recipients are counted, not {possible:?}"));
        let interruptions = self.applied_in_doubt + self.not_applied;
        self.check(interruptions >= FEWEST_INTERRUPTIONS, || {
            format!("only {interruptions} operations were interrupted")
        });
    }
}

async fn perform(store: &TestStore, interrupted: &Interrupted) -> Result<(), StorageError> {
    match interrupted {
        Interrupted::Accept(message) => store.queue.accept(message.clone()).await.map(drop),
        Interrupted::Report { attempt, .. } => store.queue.record_attempt(attempt.clone()).await,
        Interrupted::Claim => store.queue.claim("worker-2", 100, store.now(), LEASE).await.map(drop),
        Interrupted::Flush => store.statistics.flush().await,
        Interrupted::Maintenance => store.maintenance.run(store.now()).await.map(drop),
    }
}

async fn again<T>(call: impl AsyncFn() -> Result<T, StorageError>) -> T {
    for _ in 0..3 {
        match call().await {
            Err(error) if error.is_unavailable() => {}
            result => return result.expect("the store answers"),
        }
    }

    call().await.expect("the store answers after the outage")
}
