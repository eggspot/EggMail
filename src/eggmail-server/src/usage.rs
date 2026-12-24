use std::collections::BTreeMap;
use std::iter::Sum;
use std::ops::AddAssign;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_smtp_server::MailGate;
use eggmail_storage::Storage;
use eggmail_storage::instants::{day_number, day_start};
use eggmail_storage::records::{Mailbox, UsageSnapshot};
use time::OffsetDateTime;
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;

use crate::error::Result;

const LOG_SOURCE: &str = "usage";
const LEASE_NAME: &str = "usage-count";
const LEASE: Duration = Duration::from_mins(25);
const BETWEEN_LOOKS: Duration = Duration::from_mins(10);
const BETWEEN_COUNTS: Duration = Duration::from_hours(1);
const MAILBOXES_AT_ONCE: usize = 500;
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageAmounts {
    pub mailbox_count: i64,
    pub message_count: i64,
    pub mailbox_bytes: i64,
    pub inbound_bytes: i64,
    pub history_bytes: i64,
}

impl UsageAmounts {
    pub fn total_bytes(&self) -> i64 {
        self.mailbox_bytes + self.inbound_bytes + self.history_bytes
    }
}

impl AddAssign for UsageAmounts {
    fn add_assign(&mut self, other: Self) {
        self.mailbox_count += other.mailbox_count;
        self.message_count += other.message_count;
        self.mailbox_bytes += other.mailbox_bytes;
        self.inbound_bytes += other.inbound_bytes;
        self.history_bytes += other.history_bytes;
    }
}

impl Sum for UsageAmounts {
    fn sum<I: Iterator<Item = Self>>(amounts: I) -> Self {
        amounts.fold(Self::default(), |mut total, amounts| {
            total += amounts;
            total
        })
    }
}

pub async fn of_mailboxes(storage: &Storage, mailboxes: &[Mailbox]) -> Result<Vec<UsageAmounts>> {
    let ids: Vec<_> = mailboxes.iter().map(|mailbox| mailbox.id).collect();
    let usage = storage.mail.usage(&ids).await?;
    let usage: BTreeMap<_, _> = usage.into_iter().map(|usage| (usage.mailbox_id, usage)).collect();
    let amounts_of = |id: &Uuid| UsageAmounts {
        mailbox_count: 1,
        message_count: usage.get(id).map_or(0, |usage| usage.message_count),
        mailbox_bytes: usage.get(id).map_or(0, |usage| usage.used_bytes),
        ..UsageAmounts::default()
    };
    Ok(ids.iter().map(amounts_of).collect())
}

pub async fn of_domains(
    storage: &Storage,
    tenant_id: Uuid,
    now: OffsetDateTime,
) -> Result<BTreeMap<Option<Uuid>, UsageAmounts>> {
    let mut domains = BTreeMap::<Option<Uuid>, UsageAmounts>::new();
    let mut after = Uuid::nil();
    loop {
        let mailboxes = storage.config.mailboxes_after(Some(tenant_id), None, after, MAILBOXES_AT_ONCE).await?;
        let Some(last) = mailboxes.last() else {
            break;
        };
        after = last.id;
        for (mailbox, amounts) in mailboxes.iter().zip(of_mailboxes(storage, &mailboxes).await?) {
            *domains.entry(Some(mailbox.domain_id)).or_default() += amounts;
        }
    }

    for ((_, domain_id), amounts) in outside_mailboxes(storage, Some(&[tenant_id]), now).await? {
        *domains.entry(domain_id).or_default() += amounts;
    }

    Ok(domains)
}

pub async fn of_tenants(
    storage: &Storage,
    tenant_ids: &[Uuid],
    now: OffsetDateTime,
) -> Result<BTreeMap<Uuid, UsageAmounts>> {
    let mut tenants = BTreeMap::<Uuid, UsageAmounts>::new();
    for usage in storage.mail.usage_of_tenants(tenant_ids).await? {
        let amounts = tenants.entry(usage.tenant_id).or_default();
        amounts.mailbox_bytes += usage.used_bytes;
        amounts.message_count += usage.message_count;
    }

    for (tenant_id, count) in storage.config.mailbox_counts(tenant_ids).await? {
        tenants.entry(tenant_id).or_default().mailbox_count += count;
    }

    for ((tenant_id, _), amounts) in outside_mailboxes(storage, Some(tenant_ids), now).await? {
        *tenants.entry(tenant_id).or_default() += amounts;
    }

    Ok(tenants)
}

async fn outside_mailboxes(
    storage: &Storage,
    tenant_ids: Option<&[Uuid]>,
    now: OffsetDateTime,
) -> Result<BTreeMap<(Uuid, Option<Uuid>), UsageAmounts>> {
    let mut domains = BTreeMap::<(Uuid, Option<Uuid>), UsageAmounts>::new();
    for inbound in storage.inbound.stored_bytes(tenant_ids).await? {
        domains.entry((inbound.tenant_id, inbound.domain_id)).or_default().inbound_bytes += inbound.bytes;
    }

    let first_day = storage.options().first_day_with_content(now);
    for history in storage.config.history_usage(tenant_ids, first_day).await? {
        domains.entry((history.tenant_id, history.domain_id)).or_default().history_bytes += history.bytes;
    }

    Ok(domains)
}

#[derive(Debug, Clone, Copy, Default)]
struct Done {
    history_counted_at: Option<OffsetDateTime>,
    last_day: Option<i64>,
}

pub struct UsageCounter {
    storage: Arc<Storage>,
    mail_gate: MailGate,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    owner: String,
    done: Mutex<Done>,
}

impl UsageCounter {
    pub fn new(storage: Arc<Storage>, mail_gate: MailGate, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        let owner = format!("{LEASE_NAME}-{}", ids::compact(ids::new_id()));
        Self { storage, mail_gate, clock, log, owner, done: Mutex::default() }
    }

    pub async fn run(&self) {
        let mut ticks = interval(BETWEEN_LOOKS);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.run_once().await {
                let message = "counting the storage in use failed; it is tried again";
                self.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
            }
        }
    }

    pub async fn run_once(&self) -> Result<()> {
        if !self.mail_gate.is_open() || !self.is_in_charge().await? {
            return Ok(());
        }

        let now = self.clock.now();
        let (today, done) = (day_number(now), self.done());
        let yesterday = today - 1;
        let last_day = self.storage.config.last_usage_day().await?.max(done.last_day);
        if last_day.is_none_or(|day| day < yesterday) {
            if self.count_history(self.first_day_that_can_have_changed(now, last_day), today).await? {
                self.save_totals_of(yesterday, now).await?;
                self.remember(Done { history_counted_at: Some(now), last_day: Some(yesterday) });
            }
        } else if done.history_counted_at.is_none_or(|at| now - at >= BETWEEN_COUNTS)
            && self.count_history(yesterday, today).await?
        {
            self.remember(Done { history_counted_at: Some(now), last_day });
        }

        Ok(())
    }

    fn first_day_that_can_have_changed(&self, now: OffsetDateTime, last_day: Option<i64>) -> i64 {
        let options = self.storage.options();
        let first_day_with_content = options.first_day_with_content(now);
        let Some(last_day) = last_day else {
            return first_day_with_content;
        };
        let days_in_queue = options.queue.max_lifetime.as_secs().div_ceil(SECONDS_PER_DAY);
        let first_day_in_queue = day_number(now) - i64::try_from(days_in_queue).unwrap_or(i64::MAX) - 1;
        last_day.min(first_day_in_queue).max(first_day_with_content)
    }

    async fn count_history(&self, first_day: i64, last_day: i64) -> Result<bool> {
        for day in first_day..=last_day {
            if !self.is_in_charge().await? {
                return Ok(false);
            }

            let stored = self.storage.history.stored_bytes(day).await?;
            self.storage.config.replace_history_usage(day, &stored).await?;
        }

        Ok(true)
    }

    async fn save_totals_of(&self, day: i64, now: OffsetDateTime) -> Result<()> {
        let config = &self.storage.config;
        let end_of_day = day_start(day + 1);
        let mut after = Uuid::nil();
        loop {
            let mut mailboxes = config.mailboxes_after(None, None, after, MAILBOXES_AT_ONCE).await?;
            let Some(last) = mailboxes.last() else {
                break;
            };
            after = last.id;
            mailboxes.retain(|mailbox| mailbox.created_at < end_of_day);
            let amounts = of_mailboxes(&self.storage, &mailboxes).await?;
            let to_snapshot = |(mailbox, amounts): (&Mailbox, UsageAmounts)| {
                snapshot(day, (mailbox.tenant_id, mailbox.domain_id, mailbox.id), amounts)
            };
            let snapshots: Vec<_> = mailboxes.iter().zip(amounts).map(to_snapshot).collect();
            config.save_usage_snapshots(&snapshots).await?;
        }

        let mut domains = outside_mailboxes(&self.storage, None, now).await?;
        let known = config.domains(None).await?.into_iter().filter(|domain| domain.created_at < end_of_day);
        for domain in known {
            domains.entry((domain.tenant_id, Some(domain.id))).or_default();
        }

        let to_snapshot = |((tenant_id, domain_id), amounts): ((Uuid, Option<Uuid>), UsageAmounts)| {
            snapshot(day, (tenant_id, domain_id.unwrap_or_default(), Uuid::nil()), amounts)
        };
        let snapshots: Vec<_> = domains.into_iter().map(to_snapshot).collect();
        config.save_usage_snapshots(&snapshots).await?;
        Ok(())
    }

    async fn is_in_charge(&self) -> Result<bool> {
        let now = self.clock.now();
        Ok(self.storage.config.acquire_lease(LEASE_NAME, &self.owner, LEASE, now).await?.is_some())
    }

    fn done(&self) -> Done {
        *self.done.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remember(&self, done: Done) {
        *self.done.lock().unwrap_or_else(PoisonError::into_inner) = done;
    }
}

fn snapshot(day: i64, (tenant_id, domain_id, mailbox_id): (Uuid, Uuid, Uuid), amounts: UsageAmounts) -> UsageSnapshot {
    UsageSnapshot {
        day,
        tenant_id,
        domain_id,
        mailbox_id,
        mailbox_bytes: amounts.mailbox_bytes,
        inbound_bytes: amounts.inbound_bytes,
        history_bytes: amounts.history_bytes,
        message_count: amounts.message_count,
    }
}
