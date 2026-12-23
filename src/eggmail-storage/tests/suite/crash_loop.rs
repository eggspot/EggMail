use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Debug;
use std::ops::Range;
use std::time::Duration;

use eggmail_storage::StorageError;
use eggmail_storage::options::RetentionOptions;
use eggmail_storage::records::{
    AcceptedMessage, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, IntakeResult, MessageEventType,
    QueueStatistics, STAT_COUNTERS, StatCounter, StatCounts, StatKey, StatPeriod, SuppressionReason, WebhookAttempt,
    WebhookAttemptResult,
};
use eggmail_testkit::{Random, accelerated};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::crash_loop_configuration::SavedConfiguration;
use crate::harness::{Claim, DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, draft, key, sorted};

const SEED: u64 = 20_261_016;
const STEPS: usize = 260;
const LEASE: Duration = Duration::from_secs(5 * 60);
const KEY_LIFETIME: Duration = DAY;
const EVERYTHING: usize = 100_000;
const WORKER: &str = "worker-1";
const REAPER: &str = "reaper";
const TRACE_LINES: usize = 150;

struct Lease {
    owner: &'static str,
    until: OffsetDateTime,
}

struct Delivery {
    id: Uuid,
    message: usize,
    tenant_id: Uuid,
    address: String,
    due_at: OffsetDateTime,
    expires_at: OffsetDateTime,
    end: Option<MessageEventType>,
    lease: Option<Lease>,
    was_lost: bool,
    attempts: i64,
    last_claim: Option<ClaimedDelivery>,
}

impl Delivery {
    fn is_open(&self) -> bool {
        self.end.is_none()
    }

    fn is_leased_at(&self, now: OffsetDateTime) -> bool {
        self.lease.as_ref().is_some_and(|lease| lease.until > now)
    }

    fn is_held_by(&self, owner: &str) -> bool {
        self.is_open() && self.lease.as_ref().is_some_and(|lease| lease.owner == owner)
    }

    fn has_expired_lease(&self, now: OffsetDateTime) -> bool {
        self.is_open() && self.lease.as_ref().is_some_and(|lease| lease.until <= now)
    }
}

struct SentMessage {
    id: Uuid,
    tenant_id: Uuid,
    at: OffsetDateTime,
    deliveries: Range<usize>,
    has_certain_history: bool,
}

struct OutboxEntry {
    due_at: OffsetDateTime,
    leased_until: OffsetDateTime,
    is_done: bool,
}

struct CrashLoop {
    store: Option<TestStore>,
    random: Random,
    seed: u64,
    step: usize,
    trace: Vec<String>,
    deliveries: Vec<Delivery>,
    positions: BTreeMap<Uuid, usize>,
    messages: Vec<SentMessage>,
    touched: BTreeSet<usize>,
    keys: Vec<(String, usize)>,
    keys_made: usize,
    stale_claims: Vec<ClaimedDelivery>,
    suppressed: BTreeSet<(Uuid, String)>,
    outbox: BTreeMap<Uuid, OutboxEntry>,
    flushed: StatCounts,
    pending: StatCounts,
    uncertain: StatCounts,
    configuration: SavedConfiguration,
    kills: usize,
}

impl CrashLoop {
    fn new(store: TestStore, seed: u64) -> Self {
        Self {
            store: Some(store),
            random: Random::new(seed),
            seed,
            step: 0,
            trace: Vec::new(),
            deliveries: Vec::new(),
            positions: BTreeMap::new(),
            messages: Vec::new(),
            touched: BTreeSet::new(),
            keys: Vec::new(),
            keys_made: 0,
            stale_claims: Vec::new(),
            suppressed: BTreeSet::new(),
            outbox: BTreeMap::new(),
            flushed: StatCounts::default(),
            pending: StatCounts::default(),
            uncertain: StatCounts::default(),
            configuration: SavedConfiguration::default(),
            kills: 0,
        }
    }

    fn store(&self) -> &TestStore {
        self.store.as_ref().expect("the store is open")
    }

    fn now(&self) -> OffsetDateTime {
        self.store().now()
    }

    fn note(&mut self, text: impl AsRef<str>) {
        let line = format!("#{} {} {}", self.step, self.now(), text.as_ref());
        self.trace.push(line);
    }

    fn fail(&self, message: &str) -> ! {
        let recent = self.trace[self.trace.len().saturating_sub(TRACE_LINES)..].join("\n  ");
        panic!(
            "step {} of seed {} (replay with EGGMAIL_ACCEL_SEED={}): {message}\n  {recent}",
            self.step, self.seed, self.seed
        );
    }

    fn check(&self, is_right: bool, message: impl FnOnce() -> String) {
        if !is_right {
            self.fail(&message());
        }
    }

    fn check_same<T: PartialEq + Debug>(&self, found: &T, expected: &T, what: &str) {
        self.check(found == expected, || format!("{what}: {found:?} instead of {expected:?}"));
    }

    fn done<T>(&self, result: Result<T, StorageError>) -> T {
        result.unwrap_or_else(|error| self.fail(&format!("the store failed: {error:?}")))
    }

    fn minutes(&mut self, range: Range<usize>) -> Duration {
        MINUTE * u32::try_from(self.random.in_range(range)).expect("a few minutes")
    }

    fn positions_where(&self, is_wanted: impl Fn(&Delivery) -> bool) -> Vec<usize> {
        (0..self.deliveries.len()).filter(|position| is_wanted(&self.deliveries[*position])).collect()
    }

    async fn run(&mut self, steps: usize) {
        self.store().add_endpoint(TENANT_A, true, &["*"]).await;
        for step in 0..steps {
            self.step = step;
            self.take_step().await;
            if step % 40 == 39 {
                self.check_queue("periodic").await;
                self.check_statistics("periodic").await;
            }
        }

        self.drain_queue().await;
        self.drain_outbox().await;
        self.check(self.kills >= 5, || format!("{} kills are too few to mean anything", self.kills));
    }

    async fn take_step(&mut self) {
        match self.random.below(100) {
            0..22 => self.accept().await,
            22..38 => self.claim_some().await,
            38..58 => self.record_one().await,
            58..63 => self.record_as_stale_holder().await,
            63..70 => self.advance_clock(),
            70..74 => self.sweep_expired(true).await,
            74..77 => self.release_leases().await,
            77..79 => self.extend_lease().await,
            79..83 => self.count_rejections().await,
            83..88 => self.dispatch_webhooks().await,
            88..90 => self.cancel_message().await,
            90..92 => self.maintain().await,
            92..95 => self.change_configuration().await,
            _ => self.restart().await,
        }
    }

    fn new_message(&mut self, tenant_id: Uuid) -> AcceptedMessage {
        let mut addresses: Vec<String> = Vec::new();
        for _ in 0..self.random.in_range(1..4) {
            let user = self.random.below(12);
            let address = format!("user{user}@dest{}.example", user % 3);
            if !addresses.contains(&address) {
                addresses.push(address);
            }
        }

        let recipients: Vec<&str> = addresses.iter().map(String::as_str).collect();
        let message = self.store().message_to(&recipients);
        let raw = self.random.in_range(200..3000);
        let raw = self.store().raw(raw);
        let expires_at =
            if self.random.chance(4) { message.received_at + 60 * self.minutes(1..40) } else { message.expires_at };
        AcceptedMessage { tenant_id, raw, expires_at, ..message }
    }

    fn pick_tenant(&mut self) -> Uuid {
        if self.random.chance(4) { TENANT_B } else { TENANT_A }
    }

    fn remember_message(&mut self, message: &AcceptedMessage, has_certain_history: bool) -> usize {
        let position = self.messages.len();
        let first = self.deliveries.len();
        for recipient in &message.recipients {
            self.positions.insert(recipient.delivery_id, self.deliveries.len());
            self.deliveries.push(Delivery {
                id: recipient.delivery_id,
                message: position,
                tenant_id: message.tenant_id,
                address: recipient.address.as_str().to_owned(),
                due_at: message.received_at,
                expires_at: message.expires_at,
                end: None,
                lease: None,
                was_lost: false,
                attempts: 0,
                last_claim: None,
            });
        }

        self.messages.push(SentMessage {
            id: message.message_id,
            tenant_id: message.tenant_id,
            at: message.received_at,
            deliveries: first..self.deliveries.len(),
            has_certain_history,
        });
        self.touched.insert(position);
        position
    }

    async fn accept(&mut self) {
        let repeated =
            (!self.keys.is_empty() && self.random.below(100) < 20).then(|| self.random.below(self.keys.len()));
        if let Some(known) = repeated {
            return self.accept_with_known_key(known).await;
        }

        let tenant_id = self.pick_tenant();
        let mut message = self.new_message(tenant_id);
        let has_key = self.random.below(100) < 25;
        if has_key {
            self.keys_made += 1;
            message.idempotency = key(&format!("key-{}", self.keys_made));
        }

        let position = self.accept_new(message).await;
        if has_key {
            self.keys.push((format!("key-{}", self.keys_made), position));
        }
    }

    async fn accept_with_known_key(&mut self, known: usize) {
        let (name, original) = self.keys[known].clone();
        let SentMessage { id: original_id, tenant_id, at, .. } = self.messages[original];
        let age = self.now() - at;
        let mut message = self.new_message(tenant_id);
        message.idempotency = key(&name);
        if age >= KEY_LIFETIME {
            self.keys[known].1 = self.accept_new(message).await;
            return;
        }

        self.note(format!("accept a duplicate of {name}"));
        let answer = self.done(self.store().queue.accept(message).await);
        self.check(!answer.is_accepted(), || format!("{name}, used {age} ago, was accepted again"));
        self.check_same(&answer.message_id(), &original_id, "the original of a duplicate");
    }

    async fn accept_new(&mut self, message: AcceptedMessage) -> usize {
        let to: Vec<&str> = message.recipients.iter().map(|recipient| recipient.address.as_str()).collect();
        self.note(format!("accept {} to {to:?} until {}", message.message_id, message.expires_at));
        let answer = self.done(self.store().queue.accept(message.clone()).await);
        self.check_same(&answer, &IntakeResult::Accepted(message.message_id), "the answer to a new message");
        self.pending.add(&StatCounts::of(StatCounter::Accepted, message.recipients.len() as i64));
        self.remember_message(&message, true)
    }

    async fn claim(&mut self, max: usize) -> Vec<ClaimedDelivery> {
        let now = self.now();
        let claimable = self.positions_where(|delivery| {
            delivery.is_open() && delivery.due_at <= now && delivery.expires_at > now && !delivery.is_leased_at(now)
        });
        let claim = Claim { owner: WORKER, max, lease: LEASE, now: Some(now) };
        let claimed = self.store().claim_with(claim).await;
        self.note(format!("claim {} of {} (at most {max})", claimed.len(), claimable.len()));
        self.check_same(&claimed.len(), &claimable.len().min(max), "the number of claimed deliveries");
        let distinct: HashSet<Uuid> = claimed.iter().map(|delivery| delivery.delivery_id).collect();
        self.check_same(&distinct.len(), &claimed.len(), "the number of distinct deliveries");
        for claim in &claimed {
            let position = self.positions.get(&claim.delivery_id).copied();
            let position = position.filter(|position| claimable.contains(position));
            let Some(position) = position else {
                self.fail(&format!("a delivery was claimed that was not claimable: {claim:?}"));
            };
            self.lose_expired_lease(position);
            let delivery = &self.deliveries[position];
            let found = (claim.message_id, claim.tenant_id, claim.recipient.as_str(), claim.attempt);
            let message_id = self.messages[delivery.message].id;
            let expected = (message_id, delivery.tenant_id, delivery.address.as_str(), delivery.attempts);
            self.check_same(&found, &expected, "the claimed delivery");
            self.check_same(&claim.possible_duplicate, &delivery.was_lost, "the possible duplicate");
            self.lease(position, claim, WORKER, now + LEASE);
        }

        claimed
    }

    fn lease(&mut self, position: usize, claim: &ClaimedDelivery, owner: &'static str, until: OffsetDateTime) {
        let delivery = &mut self.deliveries[position];
        delivery.lease = Some(Lease { owner, until });
        delivery.last_claim = Some(claim.clone());
        self.touched.insert(delivery.message);
    }

    fn lose_expired_lease(&mut self, position: usize) {
        let delivery = &mut self.deliveries[position];
        if delivery.lease.take().is_some() {
            delivery.was_lost = true;
            self.stale_claims.extend(delivery.last_claim.clone());
        }
    }

    fn lose_expired_leases(&mut self) {
        let now = self.now();
        for position in self.positions_where(|delivery| delivery.has_expired_lease(now)) {
            self.lose_expired_lease(position);
        }
    }

    async fn claim_some(&mut self) {
        let max = if self.random.chance(3) { EVERYTHING } else { self.random.in_range(1..12) };
        self.claim(max).await;
    }

    async fn record_one(&mut self) {
        let held = self.positions_where(|delivery| delivery.is_held_by(WORKER));
        if held.is_empty() {
            return;
        }

        let position = *self.random.pick(&held);
        let outcome = match self.random.below(100) {
            0..55 => DeliveryOutcome::Delivered,
            55..80 => DeliveryOutcome::Deferred { next_attempt_at: self.now() + self.minutes(1..120) },
            80..90 => DeliveryOutcome::Held { next_attempt_at: self.now() + self.minutes(1..30) },
            _ => DeliveryOutcome::Failed,
        };
        let claim = self.deliveries[position].last_claim.clone().expect("a held delivery was claimed");
        self.record(position, &claim, outcome).await;
    }

    async fn record_as_stale_holder(&mut self) {
        if self.stale_claims.is_empty() {
            return;
        }

        let claim = self.random.pick(&self.stale_claims).clone();
        self.record(self.positions[&claim.delivery_id], &claim, DeliveryOutcome::Delivered).await;
    }

    async fn record(&mut self, position: usize, claim: &ClaimedDelivery, outcome: DeliveryOutcome) {
        let event = draft("message.reported");
        let event_id = event.event_id;
        let attempt = DeliveryAttempt {
            possible_duplicate: claim.possible_duplicate,
            suppress: (outcome == DeliveryOutcome::Failed).then_some(SuppressionReason::HardBounce),
            webhook_events: vec![event],
            ..self.store().attempt(claim, outcome)
        };
        self.note(format!("record {outcome:?} of {} in {}", claim.recipient, claim.message_id));
        self.done(self.store().queue.record_attempt(attempt).await);
        let now = self.now();
        let delivery = &mut self.deliveries[position];
        self.touched.insert(delivery.message);
        if !delivery.is_open() {
            return;
        }

        delivery.lease = None;
        let (end, counter) = match outcome {
            DeliveryOutcome::Delivered => (Some(MessageEventType::Delivered), Some(StatCounter::Delivered)),
            DeliveryOutcome::Failed => (Some(MessageEventType::Bounced), Some(StatCounter::HardBounce)),
            DeliveryOutcome::Expired => (Some(MessageEventType::Expired), Some(StatCounter::Expired)),
            DeliveryOutcome::Deferred { next_attempt_at } => {
                delivery.due_at = next_attempt_at;
                delivery.attempts += 1;
                (None, Some(StatCounter::Deferred))
            }
            DeliveryOutcome::Held { next_attempt_at } => {
                delivery.due_at = next_attempt_at;
                (None, None)
            }
            other => panic!("the loop never records {other:?}"),
        };
        delivery.end = end;
        let tenant_id = delivery.tenant_id;
        if outcome == DeliveryOutcome::Failed {
            self.suppressed.insert((tenant_id, delivery.address.clone()));
        }

        if let Some(counter) = counter {
            self.pending.add(&StatCounts::of(counter, 1));
            if tenant_id == TENANT_A {
                self.outbox.insert(event_id, OutboxEntry { due_at: now, leased_until: START, is_done: false });
            }
        }
    }

    fn advance_clock(&mut self) {
        const JUMPS: [Duration; 7] = [
            Duration::from_secs(30),
            Duration::from_secs(6 * 60),
            Duration::from_secs(40 * 60),
            Duration::from_secs(3 * 60 * 60),
            Duration::from_secs(25 * 60 * 60),
            Duration::from_secs(2 * 24 * 60 * 60),
            Duration::from_secs(6 * 24 * 60 * 60),
        ];
        let is_short = self.random.below(100) < 60 || self.now() > START + 300 * DAY;
        let jump = if is_short { JUMPS[self.random.below(3)] } else { *self.random.pick(&JUMPS) };
        self.store().clock.advance(jump);
        self.note(format!("the clock moved by {jump:?}"));
    }

    async fn sweep_expired(&mut self, may_die: bool) {
        let now = self.now();
        let expected = self.positions_where(|delivery| {
            delivery.is_open() && delivery.expires_at <= now && !delivery.is_leased_at(now)
        });
        let expired = self.done(self.store().queue.claim_expired(REAPER, EVERYTHING, now).await);
        self.note(format!("sweep {} expired deliveries", expired.len()));
        let found = sorted(expired.iter().map(|claim| self.positions[&claim.delivery_id]));
        self.check_same(&found, &expected, "the expired deliveries");
        for claim in &expired {
            let position = self.positions[&claim.delivery_id];
            if may_die && self.random.below(100) < 30 {
                self.note(format!("the reaper dies holding {}", claim.delivery_id));
                self.lease(position, claim, REAPER, now + LEASE);
            } else {
                self.record(position, claim, DeliveryOutcome::Expired).await;
            }
        }

        let again = self.done(self.store().queue.claim_expired(REAPER, EVERYTHING, now).await);
        self.check(again.is_empty(), || "a second sweep found expired deliveries again".to_owned());
    }

    async fn release_leases(&mut self) {
        let now = self.now();
        if self.random.below(100) < 70 {
            let expected = self.positions_where(|delivery| delivery.has_expired_lease(now)).len();
            let released = self.done(self.store().queue.release_expired_leases(now).await);
            self.note(format!("release {released} expired leases"));
            self.check_same(&released, &(expected as u64), "the number of released leases");
            self.lose_expired_leases();
            return;
        }

        let held = self.positions_where(|delivery| delivery.is_held_by(WORKER));
        let released = self.done(self.store().queue.release_owned_leases(WORKER).await);
        self.note(format!("the worker gives {released} leases back"));
        self.check_same(&released, &(held.len() as u64), "the number of leases given back");
        for position in held {
            self.deliveries[position].lease = None;
        }
    }

    async fn extend_lease(&mut self) {
        let now = self.now();
        let live = self.positions_where(|delivery| delivery.is_held_by(WORKER) && delivery.is_leased_at(now));
        if live.is_empty() {
            return;
        }

        let position = *self.random.pick(&live);
        let id = self.deliveries[position].id;
        let until = now + 2 * LEASE;
        let extended = self.done(self.store().queue.extend_leases(&[id], WORKER, until).await);
        self.check(extended == 1, || "the holder could not extend its lease".to_owned());
        self.deliveries[position].lease = Some(Lease { owner: WORKER, until });
        let stolen = self.done(self.store().queue.extend_leases(&[id], "somebody-else", until + LEASE).await);
        self.check(stolen == 0, || "a stranger extended a lease".to_owned());
        self.note(format!("extend the lease of {id}"));
    }

    async fn count_rejections(&mut self) {
        let count = self.random.in_range(1..6) as i64;
        let series = StatKey {
            hour_start: self.now(),
            tenant_id: TENANT_A,
            sending_domain: "manual.example".to_owned(),
            recipient_domain: "dest0.example".to_owned(),
        };
        self.store().statistics.add(series, StatCounter::Rejected, count);
        self.pending.add(&StatCounts::of(StatCounter::Rejected, count));
        self.note(format!("count {count} rejections"));
        if self.random.below(100) < 60 {
            self.flush().await;
        }
    }

    async fn flush(&mut self) {
        self.store().flush().await;
        self.flushed.add(&std::mem::take(&mut self.pending));
        self.note("save the statistics");
    }

    async fn dispatch_webhooks(&mut self) {
        let now = self.now();
        let max = if self.random.chance(3) { EVERYTHING } else { self.random.in_range(1..10) };
        let is_due = |entry: &OutboxEntry| !entry.is_done && entry.due_at <= now && entry.leased_until <= now;
        let due: BTreeSet<Uuid> = self.outbox.iter().filter(|(_, entry)| is_due(entry)).map(|(id, _)| *id).collect();
        let claimed = self.done(self.store().webhooks.claim("dispatcher", max, now, LEASE).await);
        self.note(format!("dispatch {} of {} webhook events", claimed.len(), due.len()));
        let distinct: BTreeSet<Uuid> = claimed.iter().map(|item| item.event_id).collect();
        self.check_same(&distinct.len(), &due.len().min(max), "the number of claimed webhook events");
        self.check(distinct.len() == claimed.len() && distinct.is_subset(&due), || {
            "a webhook event was claimed twice, or was not due".to_owned()
        });
        for item in claimed {
            let result = match self.random.below(100) {
                0..60 => Some(WebhookAttemptResult::Delivered),
                60..80 => Some(WebhookAttemptResult::RetryAt(now + self.minutes(1..60))),
                80..85 => Some(WebhookAttemptResult::Failed),
                _ => None,
            };
            if let Some(result) = result {
                self.complete_webhook(item.id, result).await;
            }

            let entry = self.outbox.get_mut(&item.event_id).expect("the event is known");
            match result {
                Some(WebhookAttemptResult::RetryAt(at)) => entry.due_at = at,
                Some(_) => entry.is_done = true,
                None => entry.leased_until = now + LEASE,
            }
        }
    }

    async fn complete_webhook(&self, id: Uuid, result: WebhookAttemptResult) {
        let attempt = WebhookAttempt {
            outbox_id: id,
            at: self.now(),
            status_code: Some(if result == WebhookAttemptResult::Delivered { 200 } else { 503 }),
            duration: Duration::from_millis(5),
            error_class: None,
            response_snippet: None,
            event_type: None,
        };
        self.done(self.store().webhooks.complete(id, &attempt, result).await);
    }

    async fn cancel_message(&mut self) {
        let waiting: Vec<usize> = (0..self.messages.len())
            .filter(|message| {
                let deliveries = &self.deliveries[self.messages[*message].deliveries.clone()];
                deliveries.iter().any(Delivery::is_open)
                    && deliveries.iter().all(|delivery| !delivery.is_open() || delivery.lease.is_none())
            })
            .collect();
        if waiting.is_empty() {
            return;
        }

        let position = *self.random.pick(&waiting);
        let SentMessage { id, tenant_id, deliveries, .. } = &self.messages[position];
        let (id, tenant_id, deliveries) = (*id, *tenant_id, deliveries.clone());
        let now = self.now();
        let result = self.done(self.store().queue.cancel(tenant_id, id, None, now, None).await);
        self.note(format!("cancel {id}: {} deliveries", result.cancelled.len()));
        let mut expected = Vec::new();
        for delivery in self.deliveries[deliveries].iter_mut().filter(|delivery| delivery.is_open()) {
            delivery.end = Some(MessageEventType::Cancelled);
            expected.push(delivery.address.clone());
        }

        self.check_same(&sorted(result.cancelled), &sorted(expected), "the cancelled recipients");
        self.touched.insert(position);
    }

    async fn maintain(&mut self) {
        self.flush().await;
        self.store().maintain().await;
        self.note("run the maintenance");
        if self.store().is_postgres() {
            self.lose_expired_leases();
        }
    }

    async fn change_configuration(&mut self) {
        let store = self.store.as_ref().expect("the store is open");
        let change = self.configuration.change(store, &mut self.random).await;
        self.note(change);
    }

    async fn restart(&mut self) {
        if self.random.below(100) < 15 {
            self.flush().await;
            self.note("stop and start again");
            let store = self.store.take().expect("the store is open");
            self.store = Some(store.reopen().await);
            self.forget_leases_after_start();
        } else {
            self.kill().await;
            if self.kills % 3 != 1 {
                self.check_queue("after a kill").await;
                return;
            }
        }

        self.check_everything("after a restart").await;
    }

    async fn kill(&mut self) {
        let mut unfinished = Vec::new();
        if self.random.chance(2) {
            for _ in 0..self.random.in_range(1..4) {
                let tenant_id = self.pick_tenant();
                let message = self.new_message(tenant_id);
                let (queue, sent) = (self.store().queue.clone(), message.clone());
                unfinished.push((message, tokio::spawn(async move { queue.accept(sent).await })));
            }

            tokio::time::sleep(Duration::from_micros(self.random.below(3000) as u64)).await;
        }

        self.note(format!("KILL with {} messages on their way", unfinished.len()));
        let mut undecided = Vec::new();
        for (message, task) in unfinished {
            task.abort();
            let is_acknowledged = matches!(task.await, Ok(Ok(IntakeResult::Accepted(_))));
            undecided.push((message, is_acknowledged));
        }

        let store = self.store.take().expect("the store is open");
        self.store = Some(store.kill().await);
        self.kills += 1;
        self.pending = StatCounts::default();
        self.forget_leases_after_start();
        for (message, is_acknowledged) in undecided {
            let is_stored = self.store().raw_of(message.message_id).await.is_some();
            self.check(is_stored || !is_acknowledged, || format!("{} was acknowledged and lost", message.message_id));
            if is_stored {
                self.note(format!("{} survived (acknowledged: {is_acknowledged})", message.message_id));
                self.uncertain.add(&StatCounts::of(StatCounter::Accepted, message.recipients.len() as i64));
                self.remember_message(&message, is_acknowledged);
            }
        }
    }

    fn forget_leases_after_start(&mut self) {
        if self.store().is_postgres() {
            return;
        }

        for position in self.positions_where(|delivery| delivery.is_open() && delivery.lease.is_some()) {
            self.lose_expired_lease(position);
        }

        for entry in self.outbox.values_mut() {
            entry.leased_until = START;
        }
    }

    async fn check_everything(&mut self, when: &str) {
        self.touched.extend(0..self.messages.len());
        self.check_queue(when).await;
        self.check_statistics(when).await;
        self.configuration.check(self.store()).await;
        for (tenant_id, address) in &self.suppressed {
            let is_suppressed = self.done(self.store().config.is_suppressed(*tenant_id, address).await);
            self.check(is_suppressed, || format!("{when}: {address} bounced and must stay suppressed"));
        }

        let now = self.now();
        let alive = self.keys.iter().filter(|(_, message)| now - self.messages[*message].at < KEY_LIFETIME - MINUTE);
        for (name, message) in alive.take(8) {
            let SentMessage { id, tenant_id, .. } = self.messages[*message];
            let again = AcceptedMessage { tenant_id, idempotency: key(name), ..self.store().message() };
            let answer = self.done(self.store().queue.accept(again).await);
            let found = (answer.is_accepted(), answer.message_id());
            self.check_same(&found, &(false, id), &format!("{when}: the answer to the known key {name}"));
        }
    }

    async fn check_queue(&mut self, when: &str) {
        let now = self.now();
        let open = self.positions_where(Delivery::is_open);
        let leased = open.iter().filter(|position| self.deliveries[**position].is_leased_at(now)).count();
        let statistics = self.store().queue_statistics().await;
        let found = (statistics.queued + statistics.leased + statistics.deferred, statistics.leased);
        self.check_same(&found, &(open.len() as i64, leased as i64), &format!("{when}: all and leased deliveries"));
        for position in std::mem::take(&mut self.touched) {
            self.check_message(&self.messages[position], when).await;
        }
    }

    async fn check_message(&self, message: &SentMessage, when: &str) {
        let deliveries = &self.deliveries[message.deliveries.clone()];
        let is_open = deliveries.iter().any(Delivery::is_open);
        let has_raw = self.store().raw_of(message.id).await.is_some();
        self.check_same(&has_raw, &is_open, &format!("{when}: whether the raw message {} is kept", message.id));
        if !self.store().is_full() || !message.has_certain_history {
            return;
        }

        let detail = self.done(self.store().history.message(message.tenant_id, message.id).await);
        let Some(detail) = detail else {
            self.fail(&format!("{when}: the history lost {}", message.id));
        };
        let addresses = sorted(deliveries.iter().map(|delivery| delivery.address.clone()));
        self.check_same(&sorted(detail.recipients), &addresses, &format!("{when}: recipients of {}", message.id));
        let events = self.done(self.store().history.events(message.tenant_id, message.id).await);
        for delivery in deliveries {
            let ends: Vec<MessageEventType> = events
                .iter()
                .filter(|event| event.recipient.as_deref() == Some(delivery.address.as_str()))
                .map(|event| event.event_type)
                .filter(|event_type| is_end(*event_type))
                .collect();
            let expected: Vec<MessageEventType> = delivery.end.into_iter().collect();
            self.check_same(&ends, &expected, &format!("{when}: end of {} in {}", delivery.address, message.id));
        }
    }

    async fn check_statistics(&mut self, when: &str) {
        let (from, until) = (START - 2 * DAY, START + 2000 * DAY);
        let rows = self.done(self.store().statistics.query(None, from, until, StatPeriod::Hour).await);
        let mut stored = StatCounts::default();
        for row in rows {
            stored.add(&row.counts);
        }

        let mut most = self.flushed;
        most.add(&self.uncertain);
        for position in 0..STAT_COUNTERS {
            let found = stored.as_array()[position];
            let possible = self.flushed.as_array()[position]..=most.as_array()[position];
            self.check(possible.contains(&found), || {
                format!("{when}: counter {position} is {found}, not {possible:?}")
            });
        }

        self.flushed = stored;
        self.uncertain = StatCounts::default();
    }

    async fn drain_queue(&mut self) {
        for round in 0..40 {
            if self.deliveries.iter().all(|delivery| !delivery.is_open()) {
                break;
            }

            self.store().clock.advance(LEASE + 2 * MINUTE);
            if round % 6 == 5 {
                self.sweep_expired(false).await;
            }

            for claim in self.claim(EVERYTHING).await {
                let outcome = match self.random.below(100) {
                    0..30 if round < 4 => {
                        DeliveryOutcome::Deferred { next_attempt_at: self.now() + self.minutes(1..8) }
                    }
                    0..90 => DeliveryOutcome::Delivered,
                    _ => DeliveryOutcome::Failed,
                };
                self.record(self.positions[&claim.delivery_id], &claim, outcome).await;
            }
        }

        self.store().clock.advance(7 * DAY);
        self.sweep_expired(false).await;
        let left = self.positions_where(Delivery::is_open);
        self.check(left.is_empty(), || format!("{} deliveries were never handed out again", left.len()));
        self.flush().await;
        self.check_everything("after the drain").await;
        let statistics = self.store().queue_statistics().await;
        self.check_same(&statistics, &QueueStatistics::default(), "the drained queue");
    }

    async fn drain_outbox(&mut self) {
        self.store().clock.advance(LEASE + 2 * HOUR);
        let waiting: Vec<Uuid> = self.outbox.iter().filter(|(_, entry)| !entry.is_done).map(|(id, _)| *id).collect();
        let claimed = self.done(self.store().webhooks.claim("dispatcher", EVERYTHING, self.now(), LEASE).await);
        self.check_same(&sorted(claimed.iter().map(|item| item.event_id)), &waiting, "the last webhook events");
        for item in claimed {
            self.complete_webhook(item.id, WebhookAttemptResult::Delivered).await;
        }

        let later = self.now() + 30 * DAY;
        let left = self.done(self.store().webhooks.claim("dispatcher", EVERYTHING, later, LEASE).await);
        self.check(left.is_empty(), || "the outbox still has events".to_owned());
    }
}

fn is_end(event_type: MessageEventType) -> bool {
    matches!(
        event_type,
        MessageEventType::Delivered
            | MessageEventType::Bounced
            | MessageEventType::Expired
            | MessageEventType::Suppressed
            | MessageEventType::Cancelled
    )
}

async fn survive_kills(store: TestStore) {
    let store = store
        .reopen_with(|options| {
            options.retention = RetentionOptions {
                metadata_days: 0,
                stats_hourly_days: 0,
                stats_daily_days: 0,
                webhook_outbox_days: 0,
                webhook_attempt_log_days: 0,
                ..RetentionOptions::default()
            };
        })
        .await;
    CrashLoop::new(store, accelerated::seed(SEED)).run(accelerated::scaled(STEPS)).await;
}

on_persistent_stores! {
    async fn kills_and_restarts_lose_no_acknowledged_message_and_break_no_promise(store) {
        survive_kills(store).await;
    }
}

on_stores_without_history! {
    async fn kills_and_restarts_without_history_lose_no_acknowledged_message(store) {
        survive_kills(store).await;
    }
}
