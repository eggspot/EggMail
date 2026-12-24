use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::futures::join_all;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::{BoxFuture, ids};
use eggmail_policy::RecordsCheck;
use eggmail_storage::records::{DkimKey, Domain, DomainRecordCheck};
use time::OffsetDateTime;
use tokio::sync::Semaphore;
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;

use super::checker::{CheckedRecord, DomainCheck, DomainChecker, Finding, RecordStatus};
use super::dkim_keys::{self, RETIREMENT_GRACE};
use super::records::{ExpectedRecord, RecordPurpose};
use super::registration::DomainRegistrar;
use crate::error::Result;
use crate::platform_events::PlatformEvents;

pub const LOCK: Duration = Duration::from_mins(5);
const POLL_INTERVAL: Duration = Duration::from_secs(15);
const BATCH_SIZE: usize = 25;
const MAX_PARALLEL_DOMAINS: usize = 4;
const MAX_FOUND_LENGTH: usize = 2048;
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
const LOG_SOURCE: &str = "domains";

#[derive(Debug, Clone)]
pub struct LastCheck {
    pub checked_at: OffsetDateTime,
    pub findings: HashMap<String, Finding>,
}

pub struct DomainVerification {
    registrar: DomainRegistrar,
    checker: DomainChecker,
    platform: PlatformEvents,
    log: Arc<dyn MtaLog>,
    owner: String,
    being_checked: Mutex<HashSet<Uuid>>,
}

pub struct DomainLock<'v> {
    verification: &'v DomainVerification,
    domain_id: Uuid,
}

impl DomainVerification {
    pub fn new(
        registrar: DomainRegistrar,
        checker: DomainChecker,
        platform: PlatformEvents,
        log: Arc<dyn MtaLog>,
    ) -> Self {
        let owner = format!("domain-verification-{}", ids::compact(ids::new_id()));
        Self { registrar, checker, platform, log, owner, being_checked: Mutex::default() }
    }

    pub fn registrar(&self) -> &DomainRegistrar {
        &self.registrar
    }

    pub async fn run(&self) {
        let mut timer = interval(POLL_INTERVAL);
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            if let Err(error) = self.check_due_domains().await {
                let message = "The domain verification failed; it is tried again.";
                self.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
            }
        }
    }

    pub async fn check_due_domains(&self) -> Result<usize> {
        let due = self.registrar.config.domains_due_for_check(self.registrar.clock.now(), BATCH_SIZE).await?;
        let checked = &AtomicUsize::new(0);
        let slots = &Semaphore::new(MAX_PARALLEL_DOMAINS);
        let checks = due.iter().map(|domain| -> BoxFuture<'_, ()> {
            Box::pin(async move {
                let _slot = slots.acquire().await;
                match self.check_if_due(domain.id).await {
                    Ok(was_checked) => {
                        checked.fetch_add(usize::from(was_checked), Ordering::Relaxed);
                    }
                    Err(error) => {
                        let message = format!("The verification of domain {} failed.", domain.name);
                        self.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
                    }
                }
            })
        });
        join_all(checks).await;
        Ok(checked.load(Ordering::Relaxed))
    }

    async fn check_if_due(&self, domain_id: Uuid) -> Result<bool> {
        let Some(lock) = self.try_lock(domain_id).await? else {
            return Ok(false);
        };
        let result = async {
            let current = self.registrar.config.domain(domain_id).await?;
            let now = self.registrar.clock.now();
            let is_due = current.and_then(|domain| domain.next_check_at).is_some_and(|next| next <= now);
            Ok(is_due && self.check(domain_id).await?.is_some())
        }
        .await;
        lock.release().await;
        result
    }

    pub async fn try_lock(&self, domain_id: Uuid) -> Result<Option<DomainLock<'_>>> {
        if !self.being_checked.lock().unwrap_or_else(PoisonError::into_inner).insert(domain_id) {
            return Ok(None);
        }

        let lock = DomainLock { verification: self, domain_id };
        let (config, now) = (&self.registrar.config, self.registrar.clock.now());
        let lease = config.acquire_lease(&lease_name(domain_id), &self.owner, LOCK, now).await?;
        Ok(lease.map(|_| lock))
    }

    pub async fn check(&self, domain_id: Uuid) -> Result<Option<Domain>> {
        let config = &self.registrar.config;
        let Some(domain) = config.domain(domain_id).await? else {
            return Ok(None);
        };
        if config.gateway_connection_of_domain(domain_id).await?.is_some() {
            return Ok(Some(domain));
        }

        let keys = config.dkim_keys(domain_id).await?;
        let plan = self.plan(&domain, &keys).await?;
        let result = self.checker.check(&plan).await;
        let Some(before) = config.domain(domain_id).await? else {
            return Ok(None);
        };
        let now = self.registrar.clock.now();
        let is_conclusive = result.outcome != RecordsCheck::DnsTemporaryFailure;
        let mut updated = self.registrar.schedule.after_check(&before, result.outcome, now, result.problem.as_deref());
        if is_conclusive {
            let is_verified = |record: &CheckedRecord| {
                record.expected.purpose == RecordPurpose::ReturnPath && record.finding.status == RecordStatus::Correct
            };
            updated.return_path_verified = result.records.iter().any(is_verified);
        }

        if updated.return_path_host.is_none() {
            updated.return_path_host = self.registrar.options.return_path_host(&updated.name);
        }

        config.upsert_domain(&updated).await?;
        self.registrar.changes.note();
        if is_conclusive {
            self.activate_published_key(&updated, &keys, &result, now).await?;
        }

        self.save_findings(domain_id, &result, now).await?;
        if updated.status != before.status {
            let paused = if updated.sending_paused { "; sending paused" } else { "" };
            self.inform(&format!(
                "Domain {} is now {} (was {}){paused}.",
                updated.name,
                updated.status.name(),
                before.status.name()
            ));
            self.platform.domain_status_changed(&updated, before.status).await;
        }

        Ok(Some(updated))
    }

    pub async fn plan(&self, domain: &Domain, keys: &[DkimKey]) -> Result<Vec<ExpectedRecord>> {
        let config = &self.registrar.config;
        if config.gateway_connection_of_domain(domain.id).await?.is_some() {
            return Ok(Vec::new());
        }

        let has_inbound_routes = config.inbound_settings(domain.id).await?.is_some_and(|inbound| inbound.enabled);
        let receives_mail = has_inbound_routes
            || config.has_mailboxes(domain.id).await?
            || config.has_linked_servers(domain.id).await?;
        let now = self.registrar.clock.now();
        Ok(dkim_keys::plan_records(
            domain,
            keys,
            now,
            &self.registrar.options,
            Some(&*self.registrar.secrets),
            receives_mail,
        ))
    }

    pub async fn last_check(&self, domain_id: Uuid) -> Result<Option<LastCheck>> {
        let rows = self.registrar.config.domain_record_checks(domain_id).await?;
        let checked_at = rows.iter().map(|row| row.checked_at).max();
        let findings = rows
            .into_iter()
            .map(|row| (row.record_key, Finding { status: RecordStatus::named(&row.status), found: row.found }));
        let findings = findings.collect();
        Ok(checked_at.map(|checked_at| LastCheck { checked_at, findings }))
    }

    async fn save_findings(&self, domain_id: Uuid, result: &DomainCheck, now: OffsetDateTime) -> Result<()> {
        let config = &self.registrar.config;
        let is_conclusive = result.outcome != RecordsCheck::DnsTemporaryFailure;
        let earlier = if is_conclusive { Vec::new() } else { config.domain_record_checks(domain_id).await? };
        let rows = result.records.iter().map(|record| {
            let key = record.expected.key();
            let known = earlier.iter().find(|row| row.record_key == key);
            match (record.finding.status, known) {
                (RecordStatus::Pending, Some(known)) => known.clone(),
                (status, _) => DomainRecordCheck {
                    domain_id,
                    record_key: key,
                    status: status.name().to_owned(),
                    found: record.finding.found.as_deref().map(shortened),
                    checked_at: now,
                },
            }
        });
        Ok(config.replace_domain_record_checks(domain_id, &rows.collect::<Vec<_>>()).await?)
    }

    async fn activate_published_key(
        &self,
        domain: &Domain,
        keys: &[DkimKey],
        result: &DomainCheck,
        now: OffsetDateTime,
    ) -> Result<()> {
        let is_published = |key: &&DkimKey| {
            let name = dkim_keys::record_name(domain, key);
            result.records.iter().any(|record| {
                record.expected.purpose == RecordPurpose::Dkim
                    && record.finding.status == RecordStatus::Correct
                    && record.expected.host == name
            })
        };
        let waiting = keys.iter().filter(|key| !key.active && key.retired_at.is_none());
        let Some(next) = waiting.filter(is_published).max_by_key(|key| key.created_at) else {
            return Ok(());
        };
        self.registrar.config.set_active_dkim_key(domain.id, next.id, now).await?;
        self.registrar.changes.note();
        self.inform(&format!(
            "Domain {} now signs with DKIM selector {}; the previous key stays published for {} days.",
            domain.name,
            next.selector,
            RETIREMENT_GRACE.as_secs() / SECONDS_PER_DAY
        ));
        Ok(())
    }

    fn inform(&self, message: &str) {
        self.log.write(LogLevel::Information, LOG_SOURCE, message, None);
    }
}

impl DomainLock<'_> {
    pub async fn release(self) {
        let DomainVerification { registrar, owner, log, .. } = self.verification;
        if let Err(error) = registrar.config.release_lease(&lease_name(self.domain_id), owner).await {
            let message = "The lease of a domain verification could not be released; it expires on its own.";
            log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }
}

impl Drop for DomainLock<'_> {
    fn drop(&mut self) {
        let mut being_checked = self.verification.being_checked.lock().unwrap_or_else(PoisonError::into_inner);
        being_checked.remove(&self.domain_id);
    }
}

fn lease_name(domain_id: Uuid) -> String {
    format!("domain-verification:{}", ids::compact(domain_id))
}

fn shortened(found: &str) -> String {
    if found.len() <= MAX_FOUND_LENGTH {
        return found.to_owned();
    }

    format!("{}... (truncated)", &found[..found.floor_char_boundary(MAX_FOUND_LENGTH)])
}
