use std::collections::HashSet;
use std::error::Error;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use eggmail_auth::PublicSuffixList;
use eggmail_auth::arc::{ArcChainResult, ArcFailure, ArcValidator, SealOutcome};
use eggmail_auth::authentication_results::AuthenticationResults;
use eggmail_core::clock::Clock;
use eggmail_core::{BoxFuture, EmailAddress, LogLevel, MtaLog, ids};
use eggmail_dsn::forward_hops::MAX_HOPS;
use eggmail_dsn::sender_rewriting::is_rewritten;
use eggmail_dsn::{ForwardHopMarker, SenderRewriter};
use eggmail_mime::{AddressList, HeaderId, HeaderList, MessageHeaderEditor, MimeLimits, inspection};
use eggmail_storage::records::{
    AcceptedMessage, AcceptedRecipient, IdempotencyKey, InboundMessage, InboundRoute, InboundVerdict, IntakeResult,
    MessageSource,
};
use eggmail_storage::rules::inbound_routing::forward_key;
use eggmail_storage::{Storage, StorageError};
use time::OffsetDateTime;
use tokio::time::timeout;
use uuid::Uuid;

use super::arc_sealers::ArcSealers;
use super::metrics;
use super::result::{ActionResult, ForwardAction};
use crate::error::{Result, ServerError};
use crate::inbound::receiver::LOG_SOURCE;
use crate::ingest::Wake;
use crate::settings::Settings;
use crate::settings::inbound::ForwardingSettings;

pub const KEY_LIFETIME: Duration = Duration::from_hours(30 * 24);
pub const MAX_ARC_INSTANCES: usize = 10;
const LOCAL_DOMAINS_LIFETIME: Duration = Duration::from_secs(30);
const ARC_TIMEOUT: Duration = Duration::from_secs(5);
const OWN_FIELDS: [&str; 2] = ["X-EggMail-Dmarc", "X-EggMail-Reputation"];

#[derive(Debug, Clone)]
pub struct ForwarderOptions {
    pub authserv_id: String,
    pub bounce_domain: Option<String>,
    pub queue_lifetime: Duration,
    pub limits: ForwardingSettings,
    pub arc_timeout: Duration,
}

impl ForwarderOptions {
    pub fn of_settings(settings: &Settings, authserv_id: &str) -> Self {
        Self {
            authserv_id: authserv_id.to_owned(),
            bounce_domain: settings.delivery.bounce_domain.clone(),
            queue_lifetime: settings.storage.queue.max_lifetime,
            limits: settings.inbound.forwarding,
            arc_timeout: ARC_TIMEOUT,
        }
    }
}

pub struct ForwarderServices {
    pub storage: Arc<Storage>,
    pub rewriter: SenderRewriter,
    pub hop_marker: ForwardHopMarker,
    pub arc_validator: ArcValidator,
    pub arc_sealers: ArcSealers,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub wake_delivery: Wake,
}

pub struct Forwarder {
    services: ForwarderServices,
    options: ForwarderOptions,
    local_domains: Mutex<Option<LocalDomains>>,
}

#[derive(Clone)]
struct LocalDomains {
    names: Arc<HashSet<String>>,
    loaded_at: Duration,
}

enum NotForwarded {
    Refused(&'static str),
    Later(&'static str),
    Loop,
    AllTargetsSuppressed,
    StorageFailed(StorageError),
}

impl From<StorageError> for NotForwarded {
    fn from(error: StorageError) -> Self {
        Self::StorageFailed(error)
    }
}

impl ForwardAction for Forwarder {
    fn forward<'a>(
        &'a self,
        message: &'a InboundMessage,
        route: &'a InboundRoute,
        raw: &'a Bytes,
    ) -> BoxFuture<'a, Result<ActionResult, StorageError>> {
        Box::pin(async move {
            let reason = match self.queue_copy(message, route, raw).await {
                Ok(message_id) => {
                    (self.services.wake_delivery)();
                    return Ok(ActionResult::Forwarded(message_id));
                }
                Err(reason) => reason,
            };
            match reason {
                NotForwarded::Refused(code) => {
                    metrics::FORWARDS_REFUSED.add_for(&[code], 1);
                    Ok(ActionResult::Failed(code))
                }
                NotForwarded::Later(code) => {
                    metrics::FORWARDS_REFUSED.add_for(&[code], 1);
                    Ok(ActionResult::retry(code))
                }
                NotForwarded::Loop => {
                    metrics::FORWARD_LOOPS.add(1);
                    Ok(ActionResult::Failed("loop_detected"))
                }
                NotForwarded::AllTargetsSuppressed => Ok(ActionResult::NothingToDo("all_targets_suppressed")),
                NotForwarded::StorageFailed(error) => Err(error),
            }
        })
    }
}

impl Forwarder {
    pub fn new(services: ForwarderServices, options: ForwarderOptions) -> Self {
        Self { services, options, local_domains: Mutex::default() }
    }

    async fn queue_copy(
        &self,
        message: &InboundMessage,
        route: &InboundRoute,
        raw: &Bytes,
    ) -> Result<Uuid, NotForwarded> {
        let targets = self.targets_of(message, route).await?;
        let hops = self.services.hop_marker.read_valid_hops(raw);
        if hops >= MAX_HOPS {
            return Err(NotForwarded::Loop);
        }

        check_sender(message, raw)?;
        let targets = self.without_suppressed(message.tenant_id, targets).await?;
        self.check_backlog(message, raw.len()).await?;
        let now = self.services.clock.now();
        let envelope_from = self.envelope_from(message, now).ok_or(NotForwarded::Refused("srs_failed"))?;
        let marked = self.marked(raw, hops + 1);
        let copy = self.sealed(message, marked).await;
        let to_recipient = |address| AcceptedRecipient { delivery_id: ids::new_id_at(now), address };
        let accepted = AcceptedMessage {
            message_id: ids::new_id_at(now),
            tenant_id: message.tenant_id,
            source: MessageSource::Forward,
            envelope_from,
            recipients: targets.into_iter().map(to_recipient).collect(),
            headers_utf8: inspection::has_valid_utf8_headers(&copy),
            raw: copy.into(),
            received_at: now,
            expires_at: now + self.options.queue_lifetime,
            idempotency: Some(IdempotencyKey {
                key: forward_key(message.id),
                fingerprint: None,
                lifetime: Some(KEY_LIFETIME),
            }),
            remote_address: None,
            authenticated: None,
            content: None,
            retain_raw: false,
            sending_domain: Some(message.domain.to_lowercase()),
            sending_domain_id: Some(message.domain_id),
            message_id_header: None,
            tags: Vec::new(),
        };
        match self.services.storage.queue.accept(accepted).await? {
            IntakeResult::Accepted(message_id) => Ok(message_id),
            IntakeResult::DuplicateIdempotencyKey { message_id, .. } => {
                self.check_is_our_copy(message, message_id).await?;
                Ok(message_id)
            }
        }
    }

    async fn targets_of(
        &self,
        message: &InboundMessage,
        route: &InboundRoute,
    ) -> Result<Vec<EmailAddress>, NotForwarded> {
        let local_domains = self.local_domains().await?;
        let mut targets = Vec::with_capacity(route.forward_to.len());
        for text in &route.forward_to {
            let target = EmailAddress::parse(text, true).ok();
            let target = target.filter(|target| !target.is_null() && !target.is_address_literal());
            let target = target.ok_or(NotForwarded::Refused("invalid_forward_target"))?;
            let domain = target.domain().to_lowercase();
            let is_bounce_domain =
                self.options.bounce_domain.as_ref().is_some_and(|bounces| bounces.eq_ignore_ascii_case(&domain));
            if is_bounce_domain || domain == message.domain.to_lowercase() || local_domains.contains(&domain) {
                return Err(NotForwarded::Refused("forward_target_is_local"));
            }

            if !targets.contains(&target) {
                targets.push(target);
            }
        }

        if targets.is_empty() { Err(NotForwarded::Refused("invalid_forward_target")) } else { Ok(targets) }
    }

    async fn local_domains(&self) -> Result<Arc<HashSet<String>>, StorageError> {
        let clock = &self.services.clock;
        let known = self.local_domains.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(known) = known.filter(|known| clock.elapsed_since(known.loaded_at) < LOCAL_DOMAINS_LIFETIME) {
            return Ok(known.names);
        }

        let loaded_at = clock.monotonic();
        let enabled = self.services.storage.config.receiving_domains(self.services.clock.now()).await?;
        let names = Arc::new(enabled.iter().map(|domain| domain.domain_name.to_lowercase()).collect());
        let loaded = LocalDomains { names: Arc::clone(&names), loaded_at };
        *self.local_domains.lock().unwrap_or_else(PoisonError::into_inner) = Some(loaded);
        Ok(names)
    }

    async fn without_suppressed(
        &self,
        tenant_id: Uuid,
        targets: Vec<EmailAddress>,
    ) -> Result<Vec<EmailAddress>, NotForwarded> {
        let mut remaining = Vec::with_capacity(targets.len());
        for target in targets {
            if !self.services.storage.config.is_suppressed(tenant_id, target.as_str()).await? {
                remaining.push(target);
            }
        }

        if remaining.is_empty() { Err(NotForwarded::AllTargetsSuppressed) } else { Ok(remaining) }
    }

    async fn check_backlog(&self, message: &InboundMessage, size: usize) -> Result<(), NotForwarded> {
        let inbound = &self.services.storage.inbound;
        let backlog = inbound.forward_backlog(message.tenant_id, &message.domain).await?;
        let limits = self.options.limits;
        let is_full = |waiting: i64, added: u64, limit: u64| limit > 0 && waiting.unsigned_abs() + added > limit;
        if is_full(backlog.tenant_messages, 1, limits.max_queued_messages_per_tenant)
            || is_full(backlog.tenant_bytes, size as u64, limits.max_queued_bytes_per_tenant)
            || is_full(backlog.domain_messages, 1, limits.max_queued_messages_per_domain)
        {
            return Err(NotForwarded::Later("forward_backlog_full"));
        }

        Ok(())
    }

    fn envelope_from(&self, message: &InboundMessage, now: OffsetDateTime) -> Option<EmailAddress> {
        if message.envelope_from.is_empty() {
            return Some(EmailAddress::null());
        }

        let original = match EmailAddress::parse(&message.envelope_from, true) {
            Ok(original) if original.is_null() => return Some(original),
            Ok(original) => original,
            Err(error) => {
                let text = "the envelope sender cannot be read; the message is not forwarded";
                self.warn(message, text, Some(&error));
                return None;
            }
        };
        let rewriter = &self.services.rewriter;
        let rewritten = rewriter.address(original.domain(), original.local_part(), &message.domain, now);
        EmailAddress::parse(&rewritten, true)
            .inspect_err(|error| {
                self.warn(message, "the sender cannot be rewritten; the message is not forwarded", Some(error));
            })
            .ok()
    }

    fn marked(&self, raw: &[u8], hops: u16) -> Vec<u8> {
        let marked = self.services.hop_marker.apply(raw, hops).expect("the hop marker is a plain field");
        let mut editor = MessageHeaderEditor::new(&marked);
        for field in OWN_FIELDS {
            editor.remove(field).expect("the name of our own field is usable");
        }

        editor.to_bytes()
    }

    async fn sealed(&self, message: &InboundMessage, marked: Vec<u8>) -> Vec<u8> {
        match self.arc_headers(message, &marked).await {
            Ok(Some(headers)) => [headers, marked].concat(),
            Ok(None) => marked,
            Err(error) => {
                self.warn(message, "ARC sealing failed; the message is forwarded unsealed", Some(&error));
                marked
            }
        }
    }

    async fn arc_headers(&self, message: &InboundMessage, marked: &[u8]) -> Result<Option<Vec<u8>>> {
        let Some(sealer) = self.services.arc_sealers.sealer_for(message.tenant_id, &message.domain).await? else {
            return Ok(None);
        };
        let validation = timeout(self.options.arc_timeout, self.services.arc_validator.validate(marked));
        let chain = validation.await.unwrap_or_else(|_| {
            ArcChainResult::failed(ArcFailure::TimedOut, "the chain could not be validated in time")
        });
        let cannot_seal = |error| ServerError::new("the message cannot be sealed").caused_by(error);
        let results = self.results_of(message, marked)?;
        match sealer.seal(marked, &results, &chain).map_err(cannot_seal)? {
            SealOutcome::Sealed { headers, .. } => Ok(Some(headers)),
            SealOutcome::NotSealed(_) => Ok(None),
        }
    }

    fn results_of(&self, message: &InboundMessage, raw: &[u8]) -> Result<AuthenticationResults> {
        let id = &self.options.authserv_id;
        let headers = HeaderList::parse(raw);
        let recorded = headers
            .all(HeaderId::AuthenticationResults)
            .filter_map(|header| header.value().parse::<AuthenticationResults>().ok())
            .find(|results| results.authserv_id.eq_ignore_ascii_case(id));
        if let Some(recorded) = recorded {
            return Ok(recorded);
        }

        let auth = &message.auth;
        let (spf, dkim, dmarc) = (auth.spf.name(), auth.dkim.name(), auth.dmarc.name());
        let verdicts = format!("{id}; spf={spf}; dkim={dkim}; dmarc={dmarc}");
        verdicts.parse().map_err(|error| ServerError::new("the verdicts cannot be written").caused_by(error))
    }

    async fn check_is_our_copy(&self, message: &InboundMessage, copy_id: Uuid) -> Result<(), NotForwarded> {
        let copy = self.services.storage.history.message(message.tenant_id, copy_id).await?;
        let Some(copy) = copy else {
            return Ok(());
        };
        let envelope_from = copy.summary.envelope_from.to_lowercase();
        let is_ours = envelope_from.is_empty()
            || (is_rewritten(&envelope_from)
                && envelope_from.ends_with(&format!("@{}", message.domain.to_lowercase())));
        if is_ours {
            return Ok(());
        }

        let text = "the idempotency key of the forward belongs to another message; the message is not forwarded";
        self.warn(message, text, None);
        Err(NotForwarded::Refused("forward_key_conflict"))
    }

    fn warn(&self, message: &InboundMessage, text: &str, error: Option<&(dyn Error + 'static)>) {
        let text = format!("inbound message {}: {text}", message.id.simple());
        self.services.log.write(LogLevel::Warning, LOG_SOURCE, &text, error);
    }
}

fn check_sender(message: &InboundMessage, raw: &[u8]) -> Result<(), NotForwarded> {
    match message.auth.dmarc {
        InboundVerdict::Pass => Ok(()),
        InboundVerdict::PermError => Err(NotForwarded::Refused("unusable_from")),
        _ if is_from_elsewhere(raw, &message.domain) => Ok(()),
        InboundVerdict::TempError => Err(NotForwarded::Later("dmarc_unsettled")),
        _ => Err(NotForwarded::Refused("unauthenticated_local_sender")),
    }
}

fn is_from_elsewhere(raw: &[u8], own_domain: &str) -> bool {
    let limits = MimeLimits::default();
    let headers = HeaderList::parse(raw);
    headers.all(HeaderId::From).all(|header| {
        let addresses = AddressList::from_header(header, &limits);
        addresses.mailboxes().all(|mailbox| {
            let domain = mailbox.domain().filter(|_| mailbox.is_valid());
            domain.is_some_and(|domain| {
                !PublicSuffixList::bundled().have_same_organizational_domain(domain, own_domain)
            })
        })
    })
}
