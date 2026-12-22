use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;

use eggmail_core::EmailAddress;
use eggmail_core::log::LogLevel;
use eggmail_core::network_addresses::is_internal_network;
use eggmail_dsn::sender_rewriting::is_rewritten;
use eggmail_smtp_protocol::{PlainCredentials, RcptParameters, Reply, replies as standard};
use eggmail_smtp_server::{Envelope, Message, MessageSizeLimit, Session, SessionHandler};
use eggmail_storage::records::{InboundActionKind, InboundDmarcAction};
use eggmail_storage::rules::inbound_routing::{ascii_domain, is_postmaster, match_route};
use uuid::Uuid;

use super::configuration::InboundDomain;
use super::rate_limiter::MessagesPerMinute;
use super::receiver::{InboundReceiver, LOG_SOURCE, safe_text};
use super::{metrics, replies};
use crate::bounces::AddressKind;
use crate::error::Result;
use crate::ingest::replies as shared;
use crate::settings::inbound::BlocklistAction;

const ASSUMED_MESSAGE_BYTES: u64 = 1024 * 1024;
const MAX_UNREPORTED_BOUNCE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Undecided,
    Bounce,
    RewrittenSender,
    Inbound,
}

#[derive(Debug, Clone)]
pub struct InboundRecipient {
    pub domain: Arc<InboundDomain>,
    pub address: String,
    pub route_id: Option<Uuid>,
    pub action_kind: InboundActionKind,
}

impl InboundRecipient {
    pub fn dmarc_action(&self) -> InboundDmarcAction {
        self.domain.configuration.settings.dmarc_action
    }

    pub fn max_message_bytes(&self) -> u64 {
        largest_message(&self.domain)
    }
}

pub struct InboundTransaction {
    receiver: Arc<InboundReceiver>,
    client: IpAddr,
    kind: Kind,
    recipients: Vec<InboundRecipient>,
    counted_domains: HashSet<Uuid>,
    blocklist: BlocklistCheck,
}

enum BlocklistCheck {
    NotDone,
    Done { zone: Option<String> },
}

struct Refused {
    outcome: &'static str,
    reason: Option<&'static str>,
    reply: Reply,
}

impl Refused {
    fn new(outcome: &'static str, reply: Reply) -> Self {
        Self { outcome, reason: None, reply }
    }

    fn whole_transaction(outcome: &'static str, reply: Reply) -> Self {
        Self { outcome, reason: Some(outcome), reply }
    }
}

type Admission = Result<&'static str, Refused>;

impl InboundTransaction {
    pub(super) fn new(receiver: Arc<InboundReceiver>, client: IpAddr) -> Self {
        Self {
            receiver,
            client,
            kind: Kind::Undecided,
            recipients: Vec::new(),
            counted_domains: HashSet::new(),
            blocklist: BlocklistCheck::NotDone,
        }
    }

    async fn admit(&mut self, envelope: &Envelope, recipient: &EmailAddress) -> Result<Admission> {
        match self.receiver.services.bounces.addresses.classify(recipient, self.client).await? {
            AddressKind::Bounce => return Ok(self.decide_kind(Kind::Bounce).map(|()| "bounce")),
            AddressKind::Refused => return Ok(Err(Refused::new("unknown_mailbox", shared::NO_SUCH_USER))),
            AddressKind::NotABounceAddress => {}
        }

        let configuration = &self.receiver.services.configuration;
        if !configuration.is_available() {
            return Ok(Err(Refused::new("unavailable", shared::TEMPORARY_PROBLEM)));
        }

        let Some(domain) = configuration.find(recipient.domain()) else {
            return Ok(Err(Refused::new("relay_denied", replies::RELAY_DENIED)));
        };
        if is_rewritten(recipient.local_part()) {
            return Ok(self.admit_rewritten_sender(envelope, recipient.local_part()));
        }

        self.admit_inbound(envelope, recipient.local_part(), domain).await
    }

    fn admit_rewritten_sender(&mut self, envelope: &Envelope, local_part: &str) -> Admission {
        let services = &self.receiver.services;
        if !envelope.sender.is_null() || !services.rewriter.verify(local_part, services.clock.now()) {
            return Err(Refused::new("unknown_mailbox", replies::UNKNOWN_MAILBOX));
        }

        self.decide_kind(Kind::RewrittenSender).map(|()| "srs_bounce")
    }

    async fn admit_inbound(
        &mut self,
        envelope: &Envelope,
        local_part: &str,
        domain: Arc<InboundDomain>,
    ) -> Result<Admission> {
        if !matches!(self.kind, Kind::Undecided | Kind::Inbound) {
            return Ok(Err(mixed_kinds()));
        }

        let configuration = &domain.configuration;
        if !domain.is_served() {
            let outcome = if configuration.tenant_enabled { "domain_unverified" } else { "tenant_disabled" };
            return Ok(Err(Refused::new(outcome, replies::MAILBOX_DISABLED)));
        }

        let route = match_route(&configuration.routes, local_part);
        if route.is_none() && !is_postmaster(local_part) {
            return Ok(Err(Refused::new("unknown_mailbox", replies::UNKNOWN_MAILBOX)));
        }

        let new_recipient = InboundRecipient {
            address: format!("{}@{}", local_part.to_lowercase(), ascii_domain(&configuration.domain_name)),
            route_id: route.map(|route| route.id),
            action_kind: route.map_or(InboundActionKind::Store, |route| route.action_kind),
            domain: Arc::clone(&domain),
        };
        if let Err(refused) = self.check_limits(envelope, &domain) {
            return Ok(Err(refused));
        }
        if let Err(refused) = self.check_blocklist().await {
            return Ok(Err(refused));
        }
        if self.receiver.is_full(&domain).await? {
            return Ok(Err(Refused::new("mailbox_full", replies::MAILBOX_FULL)));
        }
        if !self.count_message(&domain) {
            return Ok(Err(Refused::new("rate_limited", replies::TOO_MANY_MESSAGES)));
        }

        self.kind = Kind::Inbound;
        let outcome = if new_recipient.route_id.is_some() { "accepted" } else { "postmaster" };
        self.recipients.push(new_recipient);
        Ok(Ok(outcome))
    }

    fn check_limits(&self, envelope: &Envelope, domain: &InboundDomain) -> Result<(), Refused> {
        let options = &self.receiver.options;
        if self.recipients.len() >= options.max_recipients {
            return Err(Refused::new("too_many", standard::TOO_MANY_RECIPIENTS));
        }

        let domain_id = domain.configuration.domain_id;
        let limiter = &self.receiver.services.rate_limiter;
        if !self.counted_domains.contains(&domain_id) && !limiter.allows(domain_id, self.client, rate_limits(domain)) {
            return Err(Refused::new("rate_limited", replies::TOO_MANY_MESSAGES));
        }

        let declared_size = envelope.parameters.size;
        let limit = self.smallest_limit().unwrap_or(u64::MAX).min(largest_message(domain));
        if declared_size.is_some_and(|size| size > limit) {
            return Err(Refused::new("message_too_large", replies::MESSAGE_TOO_BIG));
        }

        let share = options.max_transaction_bytes / (self.recipients.len() as u64 + 1);
        if declared_size.unwrap_or(ASSUMED_MESSAGE_BYTES) > share {
            return Err(Refused::whole_transaction("budget", replies::TOO_MANY_RECIPIENTS_FOR_SIZE));
        }

        Ok(())
    }

    async fn check_blocklist(&mut self) -> Result<(), Refused> {
        if matches!(self.blocklist, BlocklistCheck::NotDone) {
            let blocklist = &self.receiver.blocklist;
            let zone = if blocklist.is_enabled() && !is_internal_network(self.client) {
                blocklist.zone_listing(self.client).await.map(str::to_owned)
            } else {
                None
            };
            self.blocklist = BlocklistCheck::Done { zone };
        }

        match self.blocklist_zone() {
            Some(zone) if self.receiver.options.blocklist_action == BlocklistAction::Reject => {
                let reply = Reply::new(554, Some("5.7.1"), format!("Listed by {}", safe_text(zone)));
                Err(Refused::new("dnsbl_rejected", reply))
            }
            _ => Ok(()),
        }
    }

    fn count_message(&mut self, domain: &InboundDomain) -> bool {
        let domain_id = domain.configuration.domain_id;
        if self.counted_domains.contains(&domain_id) {
            return true;
        }

        let is_counted = self.receiver.services.rate_limiter.try_count(domain_id, self.client, rate_limits(domain));
        if is_counted {
            self.counted_domains.insert(domain_id);
        }

        is_counted
    }

    fn decide_kind(&mut self, kind: Kind) -> Result<(), Refused> {
        if self.kind != Kind::Undecided && self.kind != kind {
            return Err(mixed_kinds());
        }

        self.kind = kind;
        Ok(())
    }

    fn smallest_limit(&self) -> Option<u64> {
        self.recipients.iter().map(InboundRecipient::max_message_bytes).min()
    }

    fn blocklist_zone(&self) -> Option<&str> {
        match &self.blocklist {
            BlocklistCheck::Done { zone } => zone.as_deref(),
            BlocklistCheck::NotDone => None,
        }
    }

    async fn receive_bounce(&self, message: &Message) -> Reply {
        let services = &self.receiver.services;
        match services.bounces.receive(&message.envelope.recipients, &message.body, self.client).await {
            Ok(()) => shared::ACCEPTED,
            Err(error) => {
                shared::to_failure(services.log.as_ref(), LOG_SOURCE, "message could not be accepted", &error)
            }
        }
    }
}

impl SessionHandler for InboundTransaction {
    async fn authenticate(&mut self, _session: &Session, _credentials: PlainCredentials) -> Result<String, Reply> {
        Err(standard::AUTH_FAILED)
    }

    async fn check_sender(&mut self, _session: &Session, _envelope: &Envelope) -> Result<(), Reply> {
        self.kind = Kind::Undecided;
        self.recipients.clear();
        self.counted_domains.clear();
        Ok(())
    }

    async fn check_recipient(
        &mut self,
        _session: &Session,
        envelope: &Envelope,
        recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        let admission = self.admit(envelope, recipient).await.unwrap_or_else(|error| {
            let message = "a recipient could not be checked";
            self.receiver.services.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
            Err(Refused::new("unavailable", shared::TEMPORARY_PROBLEM))
        });
        let (outcome, answer) = match admission {
            Ok(outcome) => (outcome, Ok(())),
            Err(refused) => {
                if let Some(reason) = refused.reason {
                    metrics::TRANSACTIONS_REFUSED.add_for(&[reason], 1);
                }

                (refused.outcome, Err(refused.reply))
            }
        };
        metrics::RECIPIENTS.add_for(&[outcome], 1);
        answer
    }

    async fn start_message(&mut self, _session: &Session, envelope: &Envelope) -> Result<MessageSizeLimit, Reply> {
        match self.kind {
            Kind::Inbound if !self.receiver.slots.has_free_slot_for(self.client) => {
                metrics::TRANSACTIONS_REFUSED.add_for(&["no_verification_slot"], 1);
                metrics::MESSAGES.add_for(&["rejected_busy"], 1);
                Err(replies::BUSY)
            }
            Kind::Inbound => Ok(self.smallest_limit()),
            Kind::Bounce | Kind::RewrittenSender if !envelope.sender.is_null() => {
                Ok(Some(MAX_UNREPORTED_BOUNCE_BYTES))
            }
            Kind::Bounce | Kind::RewrittenSender | Kind::Undecided => Ok(None),
        }
    }

    async fn receive(&mut self, session: &Session, message: Message) -> Reply {
        match self.kind {
            Kind::Bounce => self.receive_bounce(&message).await,
            Kind::RewrittenSender => {
                let dropped = format!("SRS bounce dropped ({} bytes)", message.body.len());
                self.receiver.services.log.write(LogLevel::Debug, LOG_SOURCE, &dropped, None);
                shared::ACCEPTED
            }
            Kind::Inbound => {
                let zone = self.blocklist_zone();
                self.receiver.receive(self.client, session, &message, &self.recipients, zone).await
            }
            Kind::Undecided => shared::TEMPORARY_PROBLEM,
        }
    }

    fn message_refused(&mut self, _session: &Session, reply: &Reply) {
        if self.kind == Kind::Inbound {
            let outcome = if reply.code() == 552 { "rejected_size" } else { "rejected_other" };
            metrics::MESSAGES.add_for(&[outcome], 1);
        }
    }
}

fn mixed_kinds() -> Refused {
    Refused::whole_transaction("mixed_kinds", replies::MIXED_RECIPIENTS)
}

fn largest_message(domain: &InboundDomain) -> u64 {
    u64::try_from(domain.limits.max_message_bytes).unwrap_or_default()
}

fn rate_limits(domain: &InboundDomain) -> MessagesPerMinute {
    MessagesPerMinute {
        of_domain: domain.limits.max_messages_per_minute,
        of_remote: domain.limits.max_messages_per_minute_per_remote,
    }
}
