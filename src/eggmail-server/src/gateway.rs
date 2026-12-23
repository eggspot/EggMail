pub mod metrics;
pub mod returned_mail;
pub mod sender_trust;
pub mod upkeep;
pub mod waiters;

use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_gateway::held_mail::{HeldEnvelope, HeldMail};
use eggmail_gateway::links::{HandlingOutcome, HandlingReport};
use eggmail_smtp_server::MailGate;
use eggmail_storage::Storage;
use eggmail_storage::records::{
    ClaimedInboundAction, DashboardRole, GatewayLink, InboundActionKind, InboundActionOutcome, InboundActionProgress,
    InboundDmarcDisposition, InboundMessageDraft, Tenant,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{Result, ServerError};
use crate::ingest::Wake;
use crate::mailboxes::delivery::ArrivedMail;
use crate::security::api_keys::{self, KeyKind};
use crate::settings::gateway::GatewaySettings;
use crate::stored_bodies::StoredBodies;
use waiters::Waiters;

const LOG_SOURCE: &str = "gateway";
const TIME_TO_STORE: Duration = Duration::from_mins(5);
const BETWEEN_LOOKS: Duration = Duration::from_secs(5);
const BETWEEN_TOUCHES: Duration = Duration::from_mins(1);
const UNREADABLE_RETRIED_AFTER: Duration = Duration::from_hours(1);
const RETRIED_AFTER: [Duration; 4] =
    [Duration::from_mins(1), Duration::from_mins(5), Duration::from_mins(15), Duration::from_hours(1)];
const MEBIBYTE: i64 = 1024 * 1024;
const LONGEST_REASON: usize = 200;

pub struct GatewayServices {
    pub storage: Arc<Storage>,
    pub secrets: Arc<dyn SecretProtector>,
    pub bodies: StoredBodies,
    pub mail_gate: MailGate,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub wake_delivery: Wake,
    pub host_name: String,
}

pub struct Gateway {
    services: GatewayServices,
    settings: GatewaySettings,
    waiters: Waiters,
    upkeep_owner: String,
}

#[derive(Debug, Clone)]
pub struct LinkedServer {
    pub link: GatewayLink,
    pub tenant: Tenant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Open,
    Suspended,
    Offline,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    Taken,
    Unknown,
    HandedOutAgain,
}

pub struct MailToHold<'a> {
    pub link: &'a GatewayLink,
    pub domain: &'a str,
    pub recipient: &'a str,
}

impl Gateway {
    pub fn new(services: GatewayServices, settings: GatewaySettings) -> Self {
        let upkeep_owner = format!("gateway-upkeep-{}", ids::compact(ids::new_id()));
        Self { services, settings, waiters: Waiters::default(), upkeep_owner }
    }

    pub fn is_enabled(&self) -> bool {
        self.settings.enabled
    }

    pub fn settings(&self) -> &GatewaySettings {
        &self.settings
    }

    pub async fn sign_in(&self, secret: &str) -> Result<Option<LinkedServer>> {
        if !self.is_enabled() || KeyKind::of_token(secret) != Some(KeyKind::LinkedServer) {
            return Ok(None);
        }

        let digest = api_keys::digest_of(secret);
        let link = self.services.storage.config.find_gateway_link(&digest).await?;
        match link.filter(|link| verify_slices_are_equal(&link.secret_hash, &digest).is_ok()) {
            Some(link) => self.opened(link).await,
            None => Ok(None),
        }
    }

    pub async fn still_linked(&self, link_id: Uuid) -> Result<Option<LinkedServer>> {
        match self.services.storage.config.gateway_link(link_id).await? {
            Some(link) if self.is_enabled() => self.opened(link).await,
            _ => Ok(None),
        }
    }

    async fn opened(&self, link: GatewayLink) -> Result<Option<LinkedServer>> {
        let config = &self.services.storage.config;
        let owner = config.dashboard_user(link.user_id).await?;
        let owner = owner.filter(|owner| owner.enabled && owner.role != DashboardRole::Admin);
        let Some(home_tenant_id) = owner.and_then(|owner| owner.tenant_id) else {
            return Ok(None);
        };
        if home_tenant_id != link.tenant_id
            && !config.tenant(home_tenant_id).await?.is_some_and(|tenant| tenant.enabled)
        {
            return Ok(None);
        }

        let tenant = config.tenant(link.tenant_id).await?.filter(|tenant| tenant.enabled);
        Ok(tenant.map(|tenant| LinkedServer { link, tenant }))
    }

    pub async fn note_connection(&self, link: &GatewayLink) -> Result<()> {
        let now = self.services.clock.now();
        if now - link.last_connected_at >= BETWEEN_TOUCHES {
            self.services.storage.config.touch_gateway_link(link.id, now).await?;
        }

        Ok(())
    }

    pub async fn standing(&self, link: &GatewayLink, declared_bytes: u64) -> Result<Standing> {
        if !self.is_enabled() || self.opened(link.clone()).await?.is_none() {
            return Ok(Standing::Suspended);
        }

        let offline_for = self.services.clock.now() - link.last_connected_at;
        if offline_for > time::Duration::days(self.settings.max_offline_days) {
            return Ok(Standing::Offline);
        }

        let held = self.services.storage.inbound.held_gateway_mail(Some(link.id)).await?;
        let held_bytes = held.first().map_or(0, |held| held.bytes);
        let declared_bytes = i64::try_from(declared_bytes).unwrap_or(i64::MAX);
        let is_full = held_bytes.saturating_add(declared_bytes) > self.settings.max_held_megabytes * MEBIBYTE;
        Ok(if is_full { Standing::Full } else { Standing::Open })
    }

    pub fn sealed_draft(
        &self,
        mail: &ArrivedMail,
        to: &MailToHold<'_>,
        arrival: InboundMessageDraft,
    ) -> Result<InboundMessageDraft> {
        let held = HeldMail {
            envelope: HeldEnvelope {
                id: arrival.id,
                recipient: to.recipient.to_owned(),
                sender: arrival.envelope_from.clone(),
                received_at: mail.received_at,
                is_spam: mail.is_spam,
                verdict: mail.verdict_json.as_deref().and_then(|verdict| serde_json::from_str(verdict).ok()),
            },
            raw: mail.content.raw.clone(),
        };
        let sealed = self.services.secrets.protect(&held.to_bytes(), SecretPurpose::HeldMail)?;
        Ok(InboundMessageDraft {
            tenant_id: to.link.tenant_id,
            domain_id: to.link.domain_id,
            domain: to.domain.to_owned(),
            envelope_to: to.recipient.to_owned(),
            subject: None,
            disposition: InboundDmarcDisposition::None,
            route_id: Some(to.link.id),
            action_kind: InboundActionKind::Gateway,
            raw: Bytes::from(sealed),
            ..arrival
        })
    }

    pub fn wake(&self, link_id: Uuid) {
        self.waiters.wake(link_id);
    }

    pub fn forget(&self, link_id: Uuid) {
        self.waiters.end(link_id);
    }

    pub async fn next_mail(&self, link: &GatewayLink, wait: Duration) -> Result<Option<Bytes>> {
        let inbound = &self.services.storage.inbound;
        let owner = owner_of(link.id);
        let turn = self.waiters.take_turn(link.id);
        inbound.release_owned_leases(&owner).await?;
        let deadline = tokio::time::Instant::now() + wait;
        while !turn.is_over() && self.services.mail_gate.is_open() {
            let now = self.services.clock.now();
            let claimed = inbound.claim_gateway_actions(link.id, &owner, 1, now, TIME_TO_STORE).await?;
            if let Some(action) = claimed.into_iter().next() {
                match self.opened_body(&action).await {
                    Ok(content) => return Ok(Some(content)),
                    Err(error) => self.put_aside(&action, &owner, &error).await?,
                }

                continue;
            }

            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                break;
            }

            turn.woken_within(left.min(BETWEEN_LOOKS)).await;
        }

        Ok(None)
    }

    async fn opened_body(&self, action: &ClaimedInboundAction) -> Result<Bytes> {
        let stored = action.raw.clone().ok_or_else(|| ServerError::new("the message has no body"))?;
        let sealed = self.services.bodies.read(stored).await.map_err(ServerError::of)?;
        Ok(self.services.secrets.unprotect(&sealed, SecretPurpose::HeldMail)?.into())
    }

    async fn put_aside(&self, action: &ClaimedInboundAction, owner: &str, error: &ServerError) -> Result<()> {
        let id = action.message.id;
        let message = format!("held message {} cannot be read; it is tried again in an hour", ids::compact(id));
        self.services.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(error));
        let now = self.services.clock.now();
        let outcome = InboundActionOutcome {
            error: Some("unreadable".to_owned()),
            ..InboundActionOutcome::new(InboundActionProgress::RetryAt(now + UNREADABLE_RETRIED_AFTER), now)
        };
        self.services.storage.inbound.complete_action(id, owner, outcome).await?;
        Ok(())
    }

    pub async fn settle(&self, server: &LinkedServer, message_id: Uuid, report: &HandlingReport) -> Result<Settled> {
        let link = &server.link;
        let inbound = &self.services.storage.inbound;
        let is_for_link =
            |route_id: Option<Uuid>, kind| route_id == Some(link.id) && kind == InboundActionKind::Gateway;
        let message = inbound.message(link.tenant_id, message_id).await?;
        let Some(message) = message.filter(|message| is_for_link(message.route_id, message.action_kind)) else {
            return Ok(Settled::Unknown);
        };
        let now = self.services.clock.now();
        if !inbound.extend_lease(message_id, &owner_of(link.id), now + TIME_TO_STORE).await? {
            return Ok(Settled::HandedOutAgain);
        }

        let reason = report.reason.as_deref().map(|reason| reason.chars().take(LONGEST_REASON).collect::<String>());
        let (name, outcome) = match report.outcome {
            HandlingOutcome::Stored => {
                let outcome = InboundActionOutcome::new(InboundActionProgress::Done, now);
                ("stored", InboundActionOutcome { free_body: true, ..outcome })
            }
            HandlingOutcome::Later => {
                let next = InboundActionProgress::RetryAt(now + retry_delay(message.action_attempts));
                ("later", InboundActionOutcome { error: reason, ..InboundActionOutcome::new(next, now) })
            }
            HandlingOutcome::Undeliverable => {
                self.return_to_sender(&message, returned_mail::REFUSED).await?;
                let outcome = InboundActionOutcome::new(InboundActionProgress::Failed, now);
                ("undeliverable", InboundActionOutcome { error: reason, free_body: true, ..outcome })
            }
        };
        if !inbound.complete_action(message_id, &owner_of(link.id), outcome).await? {
            return Ok(Settled::HandedOutAgain);
        }

        metrics::HANDED_OVER.add_for(&[name], 1);
        Ok(Settled::Taken)
    }

    pub async fn remember_correspondents(&self, link: &GatewayLink, addresses: &[String]) -> Result<()> {
        if !link.is_shared || addresses.is_empty() {
            return Ok(());
        }

        let now = self.services.clock.now();
        Ok(self.services.storage.config.add_gateway_correspondents(link.id, addresses, now).await?)
    }

    pub async fn count_recipients(&self, link_id: Uuid, recipients: i64, now: OffsetDateTime) -> Result<bool> {
        let limit = self.settings.daily_send_limit;
        Ok(self.services.storage.config.try_count_gateway_send(link_id, recipients, limit, now).await?)
    }

    pub async fn take_back_recipients(&self, link_id: Uuid, recipients: i64, counted_at: OffsetDateTime) -> Result<()> {
        Ok(self.services.storage.config.take_back_gateway_send(link_id, recipients, counted_at).await?)
    }
}

fn owner_of(link_id: Uuid) -> String {
    format!("gateway:{}", ids::compact(link_id))
}

fn retry_delay(attempts: i64) -> Duration {
    let index = usize::try_from(attempts.saturating_sub(1)).unwrap_or_default();
    RETRIED_AFTER[index.min(RETRIED_AFTER.len() - 1)]
}
