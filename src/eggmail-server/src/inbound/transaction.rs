use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;

use eggmail_core::EmailAddress;
use eggmail_core::log::LogLevel;
use eggmail_core::network_addresses::is_internal_network;
use eggmail_dsn::sender_rewriting::is_rewritten;
use eggmail_smtp_protocol::{PlainCredentials, RcptParameters, Reply, replies as standard};
use eggmail_smtp_server::{Envelope, Message, MessageSizeLimit, Session, SessionHandler};
use eggmail_storage::records::{GatewayLink, InboundActionKind, InboundDmarcAction, MailGroup, Mailbox, MailboxStatus};
use eggmail_storage::rules::inbound_routing::{ascii_domain, is_postmaster, match_route};
use uuid::Uuid;

use super::configuration::InboundDomain;
use super::rate_limiter::MessagesPerMinute;
use super::receiver::{InboundReceiver, LOG_SOURCE, safe_text};
use super::{metrics, replies};
use crate::bounces::AddressKind;
use crate::dmarc_reports::REPORT_LOCAL_PART;
use crate::error::Result;
use crate::gateway::Standing;
use crate::ingest::replies as shared;
use crate::mailboxes::delivery::LocalPlace;
use crate::mailboxes::own_addresses::with_and_without_tag;
use crate::settings::inbound::BlocklistAction;

const ASSUMED_MESSAGE_BYTES: u64 = 1024 * 1024;
const MAX_UNREPORTED_BOUNCE_BYTES: u64 = 1024 * 1024;
const MAX_REPORT_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Undecided,
    Bounce,
    RewrittenSender,
    Inbound,
    Mailbox,
    LinkedServer,
    DmarcReports(Uuid),
}

impl Kind {
    fn takes_messages(self) -> bool {
        matches!(self, Self::Inbound | Self::Mailbox | Self::LinkedServer)
    }
}

#[derive(Debug, Clone)]
pub struct LinkedAddress {
    pub link: GatewayLink,
    pub address: String,
}

#[derive(Debug, Clone)]
pub enum Destination {
    Route { route_id: Option<Uuid>, action_kind: InboundActionKind },
    Mailbox(Arc<Mailbox>),
    Group(Arc<MailGroup>),
    LinkedServer(Arc<LinkedAddress>),
}

#[derive(Debug, Clone)]
pub struct InboundRecipient {
    pub domain: Arc<InboundDomain>,
    pub address: String,
    pub destination: Destination,
}

impl InboundRecipient {
    pub fn dmarc_action(&self) -> InboundDmarcAction {
        let action = self.domain.configuration.settings.dmarc_action;
        let is_recorded_only = action == InboundDmarcAction::RecordOnly;
        if is_recorded_only && self.is_for_a_reader() { InboundDmarcAction::Flag } else { action }
    }

    pub fn is_for_a_reader(&self) -> bool {
        !matches!(self.destination, Destination::Route { .. })
    }

    pub fn local_place(&self) -> Option<LocalPlace> {
        match &self.destination {
            Destination::Mailbox(mailbox) => Some(LocalPlace::Mailbox(Arc::clone(mailbox))),
            Destination::Group(group) => Some(LocalPlace::Group(Arc::clone(group))),
            Destination::Route { .. } | Destination::LinkedServer(_) => None,
        }
    }

    pub fn linked_address(&self) -> Option<&Arc<LinkedAddress>> {
        match &self.destination {
            Destination::LinkedServer(linked) => Some(linked),
            Destination::Route { .. } | Destination::Mailbox(_) | Destination::Group(_) => None,
        }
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

        if matches!(self.kind, Kind::Bounce | Kind::RewrittenSender) {
            return Ok(Err(mixed_kinds()));
        }
        if !domain.is_served() {
            let is_disabled = !domain.configuration.tenant_enabled;
            let outcome = if is_disabled { "tenant_disabled" } else { "domain_unverified" };
            return Ok(Err(Refused::new(outcome, replies::MAILBOX_DISABLED)));
        }

        let local_part = recipient.local_part().to_lowercase();
        if domain.configuration.has_mailboxes
            && let Some(mailbox) = self.find_mailbox(&local_part, &domain).await?
        {
            return self.admit_mailbox(envelope, &local_part, mailbox, domain).await;
        }
        if domain.configuration.has_mailboxes
            && let Some(group) = self.find_group(&local_part, &domain).await?
        {
            return self.admit_group(envelope, &local_part, group, domain).await;
        }
        if domain.configuration.has_linked_servers
            && let Some(linked) = self.find_linked_server(&local_part, &domain).await?
        {
            return self.admit_linked_server(envelope, &local_part, linked, domain).await;
        }
        if local_part == REPORT_LOCAL_PART && match_route(&domain.configuration.routes, &local_part).is_none() {
            return Ok(self.admit_reports(envelope, &domain));
        }

        self.admit_inbound(envelope, &local_part, domain).await
    }

    async fn find_mailbox(&self, local_part: &str, domain: &InboundDomain) -> Result<Option<Mailbox>> {
        let config = &self.receiver.services.storage.config;
        for name in with_and_without_tag(local_part) {
            let mailbox = config.mailbox_by_address(&address_of(name, domain)).await?;
            let usable = mailbox.filter(|mailbox| mailbox.status != MailboxStatus::Deleted);
            if usable.is_some() {
                return Ok(usable);
            }
        }

        Ok(None)
    }

    async fn find_group(&self, local_part: &str, domain: &InboundDomain) -> Result<Option<MailGroup>> {
        for name in with_and_without_tag(local_part) {
            let group = self.receiver.services.storage.config.mail_group_by_address(&address_of(name, domain)).await?;
            if group.is_some() {
                return Ok(group);
            }
        }

        Ok(None)
    }

    async fn admit_group(
        &mut self,
        envelope: &Envelope,
        local_part: &str,
        group: MailGroup,
        domain: Arc<InboundDomain>,
    ) -> Result<Admission> {
        if !matches!(self.kind, Kind::Undecided | Kind::Mailbox) {
            return Ok(Err(mixed_kinds()));
        }
        if let Err(refused) = self.check_limits(envelope, &domain) {
            return Ok(Err(refused));
        }
        if let Err(refused) = self.check_blocklist().await {
            return Ok(Err(refused));
        }
        if !self.count_message(&domain) {
            return Ok(Err(Refused::new("rate_limited", replies::TOO_MANY_MESSAGES)));
        }

        self.kind = Kind::Mailbox;
        self.recipients.push(InboundRecipient {
            address: address_of(local_part, &domain),
            destination: Destination::Group(Arc::new(group)),
            domain,
        });
        Ok(Ok("group"))
    }

    async fn find_linked_server(&self, local_part: &str, domain: &InboundDomain) -> Result<Option<LinkedAddress>> {
        for name in with_and_without_tag(local_part) {
            let address = address_of(name, domain);
            if let Some(link) = self.receiver.services.storage.config.gateway_link_by_address(&address).await? {
                return Ok(Some(LinkedAddress { link, address }));
            }
        }

        Ok(None)
    }

    async fn admit_linked_server(
        &mut self,
        envelope: &Envelope,
        local_part: &str,
        linked: LinkedAddress,
        domain: Arc<InboundDomain>,
    ) -> Result<Admission> {
        if !matches!(self.kind, Kind::Undecided | Kind::LinkedServer) {
            return Ok(Err(mixed_kinds()));
        }
        if let Err(refused) = self.check_limits(envelope, &domain) {
            return Ok(Err(refused));
        }
        if let Err(refused) = self.check_blocklist().await {
            return Ok(Err(refused));
        }

        let declared_size = envelope.parameters.size.unwrap_or_default();
        match self.receiver.services.gateway.standing(&linked.link, declared_size).await? {
            Standing::Open => {}
            Standing::Suspended => {
                return Ok(Err(Refused::new("linked_server_suspended", replies::MAILBOX_DISABLED)));
            }
            Standing::Offline => return Ok(Err(Refused::new("linked_server_offline", replies::SERVER_OFFLINE))),
            Standing::Full => return Ok(Err(Refused::new("mailbox_full", replies::MAILBOX_FULL))),
        }
        if !self.count_message(&domain) {
            return Ok(Err(Refused::new("rate_limited", replies::TOO_MANY_MESSAGES)));
        }

        self.kind = Kind::LinkedServer;
        self.recipients.push(InboundRecipient {
            address: address_of(local_part, &domain),
            destination: Destination::LinkedServer(Arc::new(linked)),
            domain,
        });
        Ok(Ok("linked_server"))
    }

    async fn admit_mailbox(
        &mut self,
        envelope: &Envelope,
        local_part: &str,
        mailbox: Mailbox,
        domain: Arc<InboundDomain>,
    ) -> Result<Admission> {
        if !matches!(self.kind, Kind::Undecided | Kind::Mailbox) {
            return Ok(Err(mixed_kinds()));
        }
        if mailbox.status == MailboxStatus::Suspended {
            return Ok(Err(Refused::new("mailbox_suspended", replies::MAILBOX_DISABLED)));
        }
        if let Err(refused) = self.check_limits(envelope, &domain) {
            return Ok(Err(refused));
        }
        if let Err(refused) = self.check_blocklist().await {
            return Ok(Err(refused));
        }

        let declared_size = envelope.parameters.size.unwrap_or_default();
        if !self.receiver.services.mailboxes.has_room_for(&mailbox, declared_size).await? {
            return Ok(Err(Refused::new("mailbox_full", replies::MAILBOX_FULL)));
        }
        if !self.count_message(&domain) {
            return Ok(Err(Refused::new("rate_limited", replies::TOO_MANY_MESSAGES)));
        }

        self.kind = Kind::Mailbox;
        self.recipients.push(InboundRecipient {
            address: address_of(local_part, &domain),
            destination: Destination::Mailbox(Arc::new(mailbox)),
            domain,
        });
        Ok(Ok("mailbox"))
    }

    fn admit_reports(&mut self, envelope: &Envelope, domain: &InboundDomain) -> Admission {
        if envelope.sender.is_null() {
            return Err(Refused::new("unknown_mailbox", replies::UNKNOWN_MAILBOX));
        }

        self.check_limits(envelope, domain)?;
        if !self.count_message(domain) {
            return Err(Refused::new("rate_limited", replies::TOO_MANY_MESSAGES));
        }

        self.decide_kind(Kind::DmarcReports(domain.configuration.tenant_id)).map(|()| "dmarc_reports")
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
        let route = match_route(&configuration.routes, local_part);
        let is_known = configuration.settings.enabled && (route.is_some() || is_postmaster(local_part));
        if !is_known {
            return Ok(Err(Refused::new("unknown_mailbox", replies::UNKNOWN_MAILBOX)));
        }

        let outcome = if route.is_some() { "accepted" } else { "postmaster" };
        let new_recipient = InboundRecipient {
            address: address_of(local_part, &domain),
            destination: Destination::Route {
                route_id: route.map(|route| route.id),
                action_kind: route.map_or(InboundActionKind::Store, |route| route.action_kind),
            },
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
            kind if kind.takes_messages() && !self.receiver.slots.has_free_slot_for(self.client) => {
                metrics::TRANSACTIONS_REFUSED.add_for(&["no_verification_slot"], 1);
                metrics::MESSAGES.add_for(&["rejected_busy"], 1);
                Err(replies::BUSY)
            }
            Kind::Inbound | Kind::Mailbox | Kind::LinkedServer => Ok(self.smallest_limit()),
            Kind::Bounce | Kind::RewrittenSender if !envelope.sender.is_null() => Ok(Some(MAX_UNREPORTED_BOUNCE_BYTES)),
            Kind::DmarcReports(_) => Ok(Some(MAX_REPORT_BYTES)),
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
            Kind::Inbound | Kind::Mailbox | Kind::LinkedServer => {
                let zone = self.blocklist_zone();
                self.receiver.receive(self.client, session, &message, &self.recipients, zone).await
            }
            Kind::DmarcReports(tenant_id) => self.receiver.receive_reports(&message, tenant_id).await,
            Kind::Undecided => shared::TEMPORARY_PROBLEM,
        }
    }

    fn message_refused(&mut self, _session: &Session, reply: &Reply) {
        if self.kind.takes_messages() {
            let outcome = if reply.code() == 552 { "rejected_size" } else { "rejected_other" };
            metrics::MESSAGES.add_for(&[outcome], 1);
        }
    }
}

fn address_of(local_part: &str, domain: &InboundDomain) -> String {
    format!("{local_part}@{}", ascii_domain(&domain.configuration.domain_name))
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
