use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::Storage;
use eggmail_storage::records::{LegalHold, Mailbox, Tenant};
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;

use crate::company_policy::CompanyPolicy;
use crate::error::Result;

const LOG_SOURCE: &str = "company upkeep";
const LEASE_NAME: &str = "company-upkeep";
const LEASE: Duration = Duration::from_mins(10);
const BETWEEN_LOOKS: Duration = Duration::from_mins(5);
const LOOKS_BETWEEN_CLEANING: u32 = 12;
const MAILBOXES_AT_ONCE: usize = 200;
const TENANTS_AT_ONCE: usize = 200;
const RELEASED_AT_ONCE: usize = 100;
const PLATFORM_AUDIT_KEPT_FOR: Duration = Duration::from_hours(24 * 400);
const DMARC_REPORTS_KEPT_FOR: Duration = Duration::from_hours(24 * 400);

#[derive(Clone)]
pub struct Holds {
    storage: Arc<Storage>,
}

impl Holds {
    pub fn new(storage: Arc<Storage>) -> Self {
        Self { storage }
    }

    pub async fn apply(&self) -> Result<()> {
        let active = self.storage.config.active_legal_holds().await?;
        let mut wanted: HashSet<Uuid> = HashSet::new();
        let tenants: HashSet<Uuid> = active.iter().map(|hold| hold.tenant_id).collect();
        for tenant_id in tenants {
            let mailboxes = mailboxes_of(&self.storage, tenant_id).await?;
            let is_covered = |mailbox: &&Mailbox| {
                active.iter().any(|hold: &LegalHold| hold.covers(mailbox.tenant_id, mailbox.id))
            };
            wanted.extend(mailboxes.iter().filter(is_covered).map(|mailbox| mailbox.id));
        }

        let current: HashSet<Uuid> = self.storage.mail.mailboxes_on_hold().await?.into_iter().collect();
        for id in wanted.difference(&current) {
            self.storage.mail.set_hold(*id, true).await?;
        }

        for id in current.difference(&wanted) {
            self.storage.mail.set_hold(*id, false).await?;
        }

        Ok(())
    }
}

pub struct CompanyUpkeep {
    storage: Arc<Storage>,
    holds: Holds,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    owner: String,
}

impl CompanyUpkeep {
    pub fn new(storage: Arc<Storage>, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        let holds = Holds::new(Arc::clone(&storage));
        Self { storage, holds, clock, log, owner: format!("{LEASE_NAME}-{}", ids::compact(ids::new_id())) }
    }

    pub async fn run(&self) {
        let mut ticks = interval(BETWEEN_LOOKS);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut looks = 0_u32;
        loop {
            ticks.tick().await;
            let cleans = looks.is_multiple_of(LOOKS_BETWEEN_CLEANING);
            looks = looks.wrapping_add(1);
            if let Err(error) = self.run_once(cleans).await {
                let message = "the holds and retention rules of the companies could not be carried out; tried again";
                self.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
            }
        }
    }

    pub async fn run_once(&self, cleans: bool) -> Result<()> {
        if !self.is_in_charge().await? {
            return Ok(());
        }

        self.holds.apply().await?;
        self.forget_released_mail().await?;
        if cleans {
            self.clean().await?;
        }

        self.storage.config.release_lease(LEASE_NAME, &self.owner).await?;
        Ok(())
    }

    async fn forget_released_mail(&self) -> Result<()> {
        loop {
            let mailboxes = self.storage.mail.mailboxes_with_released_mail(RELEASED_AT_ONCE).await?;
            if mailboxes.is_empty() || !self.is_in_charge().await? {
                return Ok(());
            }

            for id in mailboxes {
                while !self.storage.mail.forget_held_step(id, self.clock.now()).await? {}
            }
        }
    }

    async fn clean(&self) -> Result<()> {
        let config = &self.storage.config;
        let now = self.clock.now();
        config.delete_audit_entries_before(None, now - PLATFORM_AUDIT_KEPT_FOR).await?;
        config.delete_dmarc_reports_before(now - DMARC_REPORTS_KEPT_FOR).await?;
        let mut after = Uuid::nil();
        loop {
            let tenants = config.tenants_after(after, TENANTS_AT_ONCE).await?;
            let Some(last) = tenants.last() else {
                return Ok(());
            };
            after = last.id;
            for tenant in &tenants {
                if !self.is_in_charge().await? {
                    return Ok(());
                }

                self.clean_company(tenant).await?;
            }
        }
    }

    async fn clean_company(&self, tenant: &Tenant) -> Result<()> {
        let policy = CompanyPolicy::of(tenant);
        let now = self.clock.now();
        self.storage.config.delete_audit_entries_before(Some(tenant.id), now - policy.keeps_audit_for()).await?;
        let limits = [(policy.keeps_mail_for(), false), (policy.keeps_discarded_for(), true)];
        if limits.iter().all(|(limit, _)| limit.is_none()) {
            return Ok(());
        }

        let mut deleted = 0;
        for mailbox in mailboxes_of(&self.storage, tenant.id).await? {
            for (kept_for, only_discarded) in limits {
                if let Some(kept_for) = kept_for {
                    let before = now - kept_for;
                    deleted +=
                        self.storage.mail.delete_older_than(mailbox.id, before, only_discarded, now).await?;
                }
            }
        }

        if deleted > 0 {
            let message = format!("{deleted} messages of tenant {} were deleted by its rules", ids::compact(tenant.id));
            self.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        }

        Ok(())
    }

    async fn is_in_charge(&self) -> Result<bool> {
        let now = self.clock.now();
        Ok(self.storage.config.acquire_lease(LEASE_NAME, &self.owner, LEASE, now).await?.is_some())
    }
}

async fn mailboxes_of(storage: &Storage, tenant_id: Uuid) -> Result<Vec<Mailbox>> {
    let mut mailboxes = Vec::new();
    let mut after = Uuid::nil();
    loop {
        let page = storage.config.mailboxes_after(Some(tenant_id), None, after, MAILBOXES_AT_ONCE).await?;
        let Some(last) = page.last() else {
            return Ok(mailboxes);
        };
        after = last.id;
        mailboxes.extend(page);
    }
}
