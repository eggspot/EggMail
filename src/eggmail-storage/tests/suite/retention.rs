use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use eggmail_storage::instants;
use eggmail_storage::options::RetentionOptions;
use eggmail_storage::records::{
    AcceptedMessage, DeliveryAttempt, DeliveryOutcome, MessageQuery, RecordedContent, WebhookAttempt,
    WebhookAttemptResult,
};
use eggmail_testkit::accelerated;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::harness::{Claim, DAY, MINUTE, START, TENANT_A, TENANT_B, TestStore, content, draft, key, sorted};

const CONTENT_DAYS: u32 = 6;
const RECENT_EVENTS: usize = 25;
const TIME_BETWEEN_TENANTS: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy)]
struct Limits {
    metadata_days: u32,
    outbox_days: u32,
    attempt_days: u32,
}

#[derive(Debug)]
struct SentMessage {
    id: Uuid,
    tenant_id: Uuid,
    at: OffsetDateTime,
    has_content: bool,
    is_raw_retained: bool,
    recipients: usize,
    events: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Delivered,
    DeliveredWithWebhook,
    Failed,
    DeferredFarAhead,
    Stuck,
}

struct Lifecycle {
    store: TestStore,
    limits: Limits,
    days: u32,
    messages: Vec<SentMessage>,
    webhooks_sent_at: Vec<OffsetDateTime>,
    keys_expire_at: Vec<OffsetDateTime>,
    deferred: Vec<Uuid>,
    stuck: Vec<Uuid>,
    deleted: BTreeMap<&'static str, u64>,
}

fn is_within(now: OffsetDateTime, at: OffsetDateTime, days: u32) -> bool {
    days == 0 || now < at + DAY * days
}

fn has_kept_day(now: OffsetDateTime, at: OffsetDateTime, days: u32) -> bool {
    days == 0 || instants::day_number(at) >= instants::day_number(now) - i64::from(days)
}

fn is_near_the_limit(now: OffsetDateTime, at: OffsetDateTime, days: u32) -> bool {
    let age = instants::day_number(now) - instants::day_number(at);
    days > 0 && (i64::from(days) - 1..=i64::from(days)).contains(&age)
}

impl Lifecycle {
    async fn run(store: TestStore, limits: Limits, days: u32) -> Self {
        let store = store
            .reopen_with(|options| {
                options.content.retention_days = CONTENT_DAYS;
                options.history.recent_events = RECENT_EVENTS;
                options.retention = RetentionOptions {
                    metadata_days: limits.metadata_days,
                    webhook_outbox_days: limits.outbox_days,
                    webhook_attempt_log_days: limits.attempt_days,
                    stats_hourly_days: 0,
                    stats_daily_days: 0,
                    ..RetentionOptions::default()
                };
            })
            .await;
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        let mut lifecycle = Self {
            store,
            limits,
            days,
            messages: Vec::new(),
            webhooks_sent_at: Vec::new(),
            keys_expire_at: Vec::new(),
            deferred: Vec::new(),
            stuck: Vec::new(),
            deleted: BTreeMap::new(),
        };
        for day in 0..days {
            lifecycle.store.clock.set_wall_clock(START + DAY * day);
            lifecycle.check_history(&format!("at the start of day {day}")).await;
            lifecycle.send_mail(TENANT_A, day).await;
            lifecycle.store.clock.advance(TIME_BETWEEN_TENANTS);
            lifecycle.send_mail(TENANT_B, day).await;
            lifecycle.dispatch_webhooks().await;
            for report in lifecycle.store.maintain().await {
                *lifecycle.deleted.entry(report.job).or_default() += report.rows;
            }

            let when = format!("after maintenance on day {day}");
            lifecycle.check_history(&when).await;
            lifecycle.check_rows(&when).await;
        }

        lifecycle.check_waiting_mail().await;
        lifecycle.check_jobs();
        lifecycle
    }

    fn mail_of(&self, tenant_id: Uuid, day: u32) -> Vec<(AcceptedMessage, Fate)> {
        let message = |name: &str, recipients: &[&str]| AcceptedMessage {
            tenant_id,
            raw: self.store.raw(300),
            content: Some(content(&format!("{name} of day {day}"))),
            ..self.store.message_to(recipients)
        };
        if tenant_id == TENANT_B {
            let without_content = AcceptedMessage { content: None, ..message("bare", &["bare@example.org"]) };
            return vec![
                (message("two", &["x@example.org", "y@example.org"]), Fate::Delivered),
                (without_content, Fate::Delivered),
            ];
        }

        let retained = AcceptedMessage { retain_raw: true, ..message("first", &["first@example.org"]) };
        let idempotency = key(&format!("key-{day}"));
        let mut mail = vec![
            (retained, Fate::DeliveredWithWebhook),
            (AcceptedMessage { idempotency, ..message("second", &["second@example.org"]) }, Fate::DeliveredWithWebhook),
            (message("third", &["third@example.org"]), Fate::Failed),
        ];
        let long_lived = |name: &str| AcceptedMessage {
            expires_at: self.store.now() + self.long_lifetime(),
            ..message(name, &["later@example.org"])
        };
        if day.is_multiple_of(10) {
            mail.push((long_lived("later"), Fate::DeferredFarAhead));
        }

        if day == 0 {
            mail.push((long_lived("stuck"), Fate::Stuck));
        }

        mail
    }

    fn long_lifetime(&self) -> Duration {
        DAY * (2 * self.days + 400)
    }

    fn far_ahead(&self) -> Duration {
        DAY * (self.days + 300)
    }

    async fn send_mail(&mut self, tenant_id: Uuid, day: u32) {
        let now = self.store.now();
        let mail = self.mail_of(tenant_id, day);
        for (message, _) in &mail {
            self.store.accept(message.clone()).await;
            if message.idempotency.is_some() {
                self.keys_expire_at.push(now + self.store.options.queue.idempotency_key_lifetime);
            }
        }

        for delivery in self.store.claim_with(Claim { max: 1000, ..Claim::default() }).await {
            let (message, fate) = mail
                .iter()
                .find(|(message, _)| message.message_id == delivery.message_id)
                .expect("only today's mail is due");
            match fate {
                Fate::Delivered => self.store.record(&delivery, DeliveryOutcome::Delivered).await,
                Fate::DeliveredWithWebhook => {
                    let attempt = self.store.attempt(&delivery, DeliveryOutcome::Delivered);
                    let webhook_events = vec![draft("message.delivered")];
                    self.store.record_attempt(DeliveryAttempt { webhook_events, ..attempt }).await;
                }
                Fate::Failed => self.store.record(&delivery, DeliveryOutcome::Failed).await,
                Fate::DeferredFarAhead => {
                    self.store.defer(&delivery, now + self.far_ahead()).await;
                    self.deferred.push(message.message_id);
                }
                Fate::Stuck => {
                    let until = now + self.long_lifetime();
                    let extended = self.store.queue.extend_leases(&[delivery.delivery_id], "worker-1", until).await;
                    assert_eq!(extended.expect("the lease is extended"), 1);
                    self.stuck.push(message.message_id);
                }
            }
        }

        for (message, _) in mail {
            let events = if self.store.is_full() {
                let events = self.store.history.events(tenant_id, message.message_id).await;
                events.expect("the history is readable").len()
            } else {
                0
            };
            self.messages.push(SentMessage {
                id: message.message_id,
                tenant_id,
                at: now,
                has_content: message.content.is_some(),
                is_raw_retained: message.retain_raw,
                recipients: message.recipients.len(),
                events,
            });
        }
    }

    async fn dispatch_webhooks(&mut self) {
        for item in self.store.claim_webhooks().await {
            let attempt = WebhookAttempt {
                outbox_id: item.id,
                at: self.store.now(),
                status_code: Some(200),
                duration: Duration::from_millis(20),
                error_class: None,
                response_snippet: Some("ok".to_owned()),
                event_type: None,
            };
            let completed = self.store.webhooks.complete(item.id, &attempt, WebhookAttemptResult::Delivered).await;
            completed.expect("the result is recorded");
            self.webhooks_sent_at.push(self.store.now());
        }
    }

    async fn check_history(&self, when: &str) {
        let now = self.store.now();
        if !self.store.is_full() {
            return;
        }

        for tenant_id in [TENANT_A, TENANT_B] {
            let mut seen = Vec::new();
            let mut query = MessageQuery { tenant_id: Some(tenant_id), limit: 40, ..MessageQuery::default() };
            loop {
                let page = self.store.history.search(&query).await.expect("the history is readable");
                seen.extend(page.items.into_iter().map(|item| item.message_id));
                query.cursor = page.next_cursor;
                if query.cursor.is_none() {
                    break;
                }
            }

            assert_eq!(seen.iter().collect::<HashSet<_>>().len(), seen.len(), "{when}: a message was listed twice");
            let visible = self.messages.iter().filter(|message| {
                message.tenant_id == tenant_id && is_within(now, message.at, self.limits.metadata_days)
            });
            assert_eq!(sorted(seen), sorted(visible.map(|message| message.id)), "{when}");
        }

        for message in &self.messages {
            if [self.limits.metadata_days, CONTENT_DAYS].iter().any(|days| is_near_the_limit(now, message.at, *days)) {
                self.check_message(message, when).await;
            }
        }
    }

    async fn check_message(&self, message: &SentMessage, when: &str) {
        let SentMessage { id, tenant_id, at, .. } = *message;
        let now = self.store.now();
        let when = format!("{when}, received {at}, now {now}");
        let detail = self.store.history.message(tenant_id, id).await.expect("the history is readable");
        let events = self.store.history.events(tenant_id, id).await.expect("the history is readable");
        if !is_within(now, at, self.limits.metadata_days) {
            assert_eq!((detail, events.len()), (None, 0), "{when}");
            return;
        }

        let content = detail.expect("the message is visible").content;
        let has_live_content = is_within(now, at, CONTENT_DAYS);
        let is_expected = match content {
            RecordedContent::NotRecorded => !message.has_content,
            RecordedContent::Available(_) => message.has_content && has_live_content,
            RecordedContent::Expired => message.has_content && !has_live_content,
        };
        assert!(is_expected, "{when}: the content is {content:?}");
        assert_eq!(events.len(), message.events, "{when}");
        let raw = self.store.retained(tenant_id, id).await;
        assert_eq!(raw.is_some(), message.is_raw_retained && has_live_content, "{when}");
    }

    async fn check_rows(&self, when: &str) {
        let now = self.store.now();
        let Limits { metadata_days, outbox_days, attempt_days } = self.limits;
        let mut expected: Vec<(&str, usize)> = Vec::new();
        if self.store.is_full() {
            let kept = |days: u32| self.messages.iter().filter(move |message| has_kept_day(now, message.at, days));
            expected.extend([
                ("message_index", kept(metadata_days).count()),
                ("message_recipient", kept(metadata_days).map(|message| message.recipients).sum()),
                ("message_event", kept(metadata_days).map(|message| message.events).sum()),
                ("message_content", kept(CONTENT_DAYS).filter(|message| message.has_content).count()),
                ("message_raw_retained", kept(CONTENT_DAYS).filter(|message| message.is_raw_retained).count()),
            ]);
        }

        let webhooks_kept =
            |days: u32| self.webhooks_sent_at.iter().filter(|at| days == 0 || **at >= now - DAY * days).count();
        let waiting = self.deferred.len() + self.stuck.len();
        expected.extend([
            ("webhook_outbox", webhooks_kept(outbox_days)),
            ("webhook_attempt", webhooks_kept(attempt_days)),
            ("api_idempotency_key", self.keys_expire_at.iter().filter(|at| **at > now).count()),
            ("delivery_queue", waiting),
            ("message_spool", waiting),
        ]);
        for (table, rows) in expected {
            assert_eq!(self.store.rows_in(table).await, rows as i64, "{table} {when}");
        }

        assert!(self.store.recent_events(None, 1000).await.len() <= RECENT_EVENTS, "{when}");
        assert!(self.store.rows_in("recent_event").await <= RECENT_EVENTS as i64, "{when}");
    }

    async fn check_waiting_mail(&self) {
        let statistics = self.store.queue_statistics().await;
        assert_eq!((statistics.queued, statistics.leased), (0, 1));
        assert_eq!(statistics.deferred, self.deferred.len() as i64);
        assert!(statistics.spool_bytes > 0);
        for message_id in self.deferred.iter().chain(&self.stuck) {
            assert!(self.store.raw_of(*message_id).await.is_some());
        }

        let when_due = self.store.now() + self.far_ahead() + DAY;
        let claim = Claim { owner: "probe", max: 1000, lease: MINUTE, now: Some(when_due) };
        let due = self.store.claim_with(claim).await;
        assert_eq!(sorted(due.iter().map(|delivery| delivery.message_id)), sorted(self.deferred.clone()));
        let released = self.store.queue.release_owned_leases("probe").await.expect("the leases are released");
        assert_eq!(released, self.deferred.len() as u64);
    }

    fn check_jobs(&self) {
        let Limits { metadata_days, outbox_days, attempt_days } = self.limits;
        assert!(self.days > metadata_days.max(CONTENT_DAYS) + 2, "the scenario is long enough to delete rows");
        let is_full = self.store.is_full();
        for (job, is_deleting) in [
            ("retention.metadata", is_full && metadata_days > 0),
            ("retention.content", is_full),
            ("retention.webhook_outbox", outbox_days > 0),
            ("retention.webhook_attempts", attempt_days > 0),
            ("idempotency.expired", true),
        ] {
            assert_eq!(self.deleted[job] > 0, is_deleting, "{job} deleted {} rows", self.deleted[job]);
        }
    }
}

fn scaled_days(days: usize) -> u32 {
    u32::try_from(accelerated::scaled(days)).expect("a number of days")
}

on_every_store! {
    async fn every_retention_limit_is_kept_to_the_second_over_many_days(store) {
        let limits = Limits { metadata_days: 12, outbox_days: 3, attempt_days: 2 };
        Lifecycle::run(store, limits, scaled_days(30)).await;
    }

    async fn a_limit_of_zero_days_keeps_everything_but_the_content(store) {
        let limits = Limits { metadata_days: 0, outbox_days: 0, attempt_days: 0 };
        let lifecycle = Lifecycle::run(store, limits, scaled_days(20)).await;
        if lifecycle.store.is_full() {
            let rows = lifecycle.store.rows_in("message_index").await;
            assert_eq!(rows, lifecycle.messages.len() as i64);
        }
    }
}
