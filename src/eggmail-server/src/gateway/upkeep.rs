use std::time::Duration;

use eggmail_core::log::LogLevel;
use eggmail_storage::records::{HeldGatewayMail, InboundActionOutcome, InboundActionProgress};
use time::OffsetDateTime;
use tokio::time::{MissedTickBehavior, interval};

use super::returned_mail::{EXPIRED, LINK_ENDED, ReturnReason};
use super::waiters::Waiters;
use super::{Gateway, LOG_SOURCE, metrics};
use crate::error::Result;

const LEASE_NAME: &str = "gateway-upkeep";
const LEASE: Duration = Duration::from_mins(5);
const BETWEEN_ROUNDS: Duration = Duration::from_mins(10);
const MESSAGES_AT_ONCE: usize = 5;

struct LetsNobodyWait<'w>(&'w Waiters);

impl Drop for LetsNobodyWait<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Gateway {
    pub async fn run(&self) {
        let _when_stopped = LetsNobodyWait(&self.waiters);
        let mut ticks = interval(BETWEEN_ROUNDS);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.run_once().await {
                let message = "mail nobody fetched could not be returned; it is tried again";
                self.services.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
            }
        }
    }

    pub async fn run_once(&self) -> Result<usize> {
        let held = self.services.storage.inbound.held_gateway_mail(None).await?;
        if held.is_empty() || !self.is_in_charge().await? {
            return Ok(0);
        }

        let mut given_up = 0;
        for held in &held {
            given_up += self.give_up_overdue(held).await?;
        }

        self.services.storage.config.release_lease(LEASE_NAME, &self.upkeep_owner).await?;
        Ok(given_up)
    }

    async fn give_up_overdue(&self, held: &HeldGatewayMail) -> Result<usize> {
        let now = self.services.clock.now();
        let is_linked = self.services.storage.config.gateway_link(held.link_id).await?.is_some();
        let (received_before, reason) = if is_linked {
            (now - time::Duration::days(self.settings.max_held_days), EXPIRED)
        } else {
            (now + time::Duration::SECOND, LINK_ENDED)
        };
        if held.oldest_received_at >= received_before {
            return Ok(0);
        }

        let mut given_up = 0;
        while self.is_in_charge().await? {
            let some = self.give_up_some(held, received_before, reason).await?;
            if some == 0 {
                break;
            }

            given_up += some;
        }

        Ok(given_up)
    }

    async fn give_up_some(
        &self,
        held: &HeldGatewayMail,
        received_before: OffsetDateTime,
        reason: ReturnReason,
    ) -> Result<usize> {
        let (inbound, now) = (&self.services.storage.inbound, self.services.clock.now());
        let owner = self.upkeep_owner.as_str();
        let overdue = inbound
            .claim_overdue_gateway_actions(held.link_id, received_before, owner, MESSAGES_AT_ONCE, now, LEASE)
            .await?;
        for action in &overdue {
            self.return_to_sender(&action.message, reason).await?;
            let outcome = InboundActionOutcome {
                error: Some(reason.name.to_owned()),
                free_body: true,
                ..InboundActionOutcome::new(InboundActionProgress::Failed, now)
            };
            inbound.complete_action(action.message.id, owner, outcome).await?;
            metrics::GIVEN_UP.add_for(&[reason.name], 1);
        }

        Ok(overdue.len())
    }

    async fn is_in_charge(&self) -> Result<bool> {
        let now = self.services.clock.now();
        let lease = self.services.storage.config.acquire_lease(LEASE_NAME, &self.upkeep_owner, LEASE, now).await?;
        Ok(lease.is_some())
    }
}
