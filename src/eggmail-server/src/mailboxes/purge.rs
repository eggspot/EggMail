use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::Storage;
use eggmail_storage::records::Mailbox;
use tokio::time::{MissedTickBehavior, interval};

use super::RESTORABLE_FOR;
use crate::error::Result;

const LOG_SOURCE: &str = "mailboxes";
const LEASE_NAME: &str = "mailbox-purge";
const LEASE: Duration = Duration::from_mins(5);
const BETWEEN_LOOKS: Duration = Duration::from_mins(1);
const MAILBOXES_AT_ONCE: usize = 20;

pub struct MailboxPurge {
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    owner: String,
}

impl MailboxPurge {
    pub fn new(storage: Arc<Storage>, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        Self { storage, clock, log, owner: format!("{LEASE_NAME}-{}", ids::compact(ids::new_id())) }
    }

    pub async fn run(&self) {
        let mut ticks = interval(BETWEEN_LOOKS);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.run_once().await {
                let message = "deleting the mail of deleted mailboxes failed; it is tried again";
                self.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
            }
        }
    }

    pub async fn run_once(&self) -> Result<usize> {
        let config = &self.storage.config;
        let deleted_before = self.clock.now() - RESTORABLE_FOR;
        let mailboxes = config.mailboxes_to_purge(deleted_before, MAILBOXES_AT_ONCE).await?;
        if mailboxes.is_empty() || !self.is_in_charge().await? {
            return Ok(0);
        }

        let mut purged = 0;
        for mailbox in &mailboxes {
            if !self.purge(mailbox).await? {
                break;
            }

            purged += 1;
        }

        config.release_lease(LEASE_NAME, &self.owner).await?;
        Ok(purged)
    }

    async fn purge(&self, mailbox: &Mailbox) -> Result<bool> {
        while !self.storage.mail.forget_held_step(mailbox.id, self.clock.now()).await? {}

        while !self.storage.mail.purge_mailbox_step(mailbox.id, self.clock.now()).await? {
            if !self.is_in_charge().await? {
                return Ok(false);
            }
        }

        self.storage.config.forget_mailbox(mailbox.id).await?;
        let message = format!("Mailbox {} was deleted for good, with its mail", ids::compact(mailbox.id));
        self.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        Ok(true)
    }

    async fn is_in_charge(&self) -> Result<bool> {
        let now = self.clock.now();
        Ok(self.storage.config.acquire_lease(LEASE_NAME, &self.owner, LEASE, now).await?.is_some())
    }
}
