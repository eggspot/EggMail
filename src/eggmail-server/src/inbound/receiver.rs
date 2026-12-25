use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::network_addresses::is_internal_network;
use eggmail_dns::DnsResolver;
use eggmail_dsn::{ForwardHopMarker, SenderRewriter};
use eggmail_mime::{MessageHeaderEditor, header_names};
use eggmail_smtp_protocol::Reply;
use eggmail_smtp_server::{Message, Session};
use eggmail_storage::Storage;
use eggmail_storage::records::{
    InboundActionKind, InboundAuthResults, InboundDmarcAction, InboundDmarcDisposition, InboundMessageDraft,
};
use uuid::Uuid;

use super::blocklist::Blocklist;
use super::configuration::{InboundConfiguration, InboundDomain};
use super::dmarc_decision::{DmarcDecision, Refusal, decide};
use super::header_analysis::{HeaderAnalysis, HeaderProblem};
use super::options::InboundReceiveOptions;
use super::rate_limiter::InboundRateLimiter;
use super::transaction::{Destination, InboundRecipient, InboundTransaction, LinkedAddress};
use super::verification_slots::VerificationSlots;
use super::verifier::{InboundClient, InboundVerification, InboundVerifier};
use super::{metrics, replies};
use crate::bounces::BounceMailbox;
use crate::dmarc_reports::reader::reports_in;
use crate::dmarc_reports::{self, DmarcObserver};
use crate::error::{Result, ServerError};
use crate::gateway::{Gateway, MailToHold, metrics as gateway_metrics};
use crate::ingest::{Wake, replies as shared};
use crate::mailboxes::delivery::{ArrivedEnvelope, ArrivedMail, LocalPlace, LocalRefusal, MailboxDelivery};
use crate::mailboxes::mail_content::{MailContent, json_of};
use crate::mailboxes::received_verdict::{ReceivedVerdict, SpamReason};
use crate::settings::inbound::BlocklistAction;
use crate::spam_filter::{ScannedMail, SpamAction, SpamFilter, SpamVerdict};

const MAX_RECEIVED_FIELDS: usize = 25;
const MAX_STORED_TEXT: usize = 255;
const MAX_SAFE_TEXT: usize = 100;
const ADDED_FIELDS_ALLOWANCE: usize = 256;
const COPIES_WHILE_DELIVERING: usize = 2;
const MAX_USAGE_ENTRIES: usize = 10_000;
const TIME_BETWEEN_WARNINGS: Duration = Duration::from_hours(1);
const FLAG_FIELD: &str = "X-EggMail-Dmarc: flagged\r\n";
pub(super) const LOG_SOURCE: &str = "inbound";
const INTERNAL_CLIENTS: &str = "client addresses look internal (an inbound connection came from a private, loopback \
                                or link-local address); SPF and per-address limits are not meaningful behind NAT, \
                                see the Inbound mail section of the operations guide";

pub struct InboundServices {
    pub storage: Arc<Storage>,
    pub configuration: Arc<InboundConfiguration>,
    pub rate_limiter: Arc<InboundRateLimiter>,
    pub dns: Arc<dyn DnsResolver>,
    pub bounces: Arc<BounceMailbox>,
    pub rewriter: SenderRewriter,
    pub hop_marker: ForwardHopMarker,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub wake_actions: Wake,
    pub mailboxes: MailboxDelivery,
    pub gateway: Arc<Gateway>,
    pub spam_filter: Option<Arc<SpamFilter>>,
    pub dmarc_observer: Option<Arc<DmarcObserver>>,
    pub assumed_client: Option<IpAddr>,
}

pub struct InboundReceiver {
    pub(super) services: InboundServices,
    pub(super) options: Arc<InboundReceiveOptions>,
    pub(super) slots: Arc<VerificationSlots>,
    pub(super) blocklist: Blocklist,
    verifier: InboundVerifier,
    usage: Mutex<HashMap<Uuid, KnownUsage>>,
    last_warning: Mutex<Option<Duration>>,
}

#[derive(Clone, Copy)]
struct KnownUsage {
    body_bytes: i64,
    counted_at: Duration,
}

struct Refused {
    outcome: &'static str,
    reason: Option<&'static str>,
    reply: Reply,
}

impl Refused {
    fn other(reply: Reply) -> Self {
        Self { outcome: "rejected_other", reason: None, reply }
    }

    fn because(reason: &'static str, outcome: &'static str, reply: Reply) -> Self {
        Self { outcome, reason: Some(reason), reply }
    }
}

struct Arrival<'a> {
    client: IpAddr,
    session: &'a Session,
    message: &'a Message,
    recipients: &'a [InboundRecipient],
    blocklist_zone: Option<&'a str>,
}

impl InboundReceiver {
    pub fn new(services: InboundServices, options: Arc<InboundReceiveOptions>) -> Self {
        let slots = VerificationSlots::new(options.max_verifications, options.max_verifications_per_remote);
        let blocklist = Blocklist::new(Arc::clone(&services.dns), &options.blocklist_zones, options.blocklist_timeout);
        let verifier =
            InboundVerifier::new(Arc::clone(&services.dns), Arc::clone(&services.clock), Arc::clone(&options));
        let (usage, last_warning) = (Mutex::default(), Mutex::default());
        Self { services, options, slots, blocklist, verifier, usage, last_warning }
    }

    pub fn connect(self: &Arc<Self>, session: &Session) -> InboundTransaction {
        let client = self.services.assumed_client.unwrap_or_else(|| session.remote.ip()).to_canonical();
        self.note_client(client, session.local.ip());
        InboundTransaction::new(Arc::clone(self), client)
    }

    pub fn note_client(&self, client: IpAddr, listener: IpAddr) {
        if is_internal_network(client) && !listener.to_canonical().is_loopback() {
            self.warn_about_internal_clients();
        }
    }

    pub fn slots(&self) -> &Arc<VerificationSlots> {
        &self.slots
    }

    pub(super) async fn is_full(&self, domain: &InboundDomain) -> Result<bool> {
        let (tenant_id, domain_id) = (domain.configuration.tenant_id, domain.configuration.domain_id);
        let domain_limit = domain.limits.max_stored_bytes;
        if domain_limit > 0 && self.stored_bytes(None, Some(domain_id)).await? >= domain_limit {
            return Ok(true);
        }

        let tenant_limit = self.options.ceilings.max_stored_bytes_per_tenant;
        Ok(tenant_limit > 0 && self.stored_bytes(Some(tenant_id), None).await? >= tenant_limit)
    }

    async fn stored_bytes(&self, tenant_id: Option<Uuid>, domain_id: Option<Uuid>) -> Result<i64> {
        let key = tenant_id.or(domain_id).unwrap_or_default();
        let clock = &self.services.clock;
        let is_recent = |known: &KnownUsage| clock.elapsed_since(known.counted_at) < self.options.usage_lifetime;
        let known = self.usage.lock().unwrap_or_else(PoisonError::into_inner).get(&key).copied();
        if let Some(known) = known.filter(is_recent) {
            return Ok(known.body_bytes);
        }

        let counted_at = clock.monotonic();
        let body_bytes = self.services.storage.inbound.usage(tenant_id, domain_id).await?.body_bytes;
        let mut usage = self.usage.lock().unwrap_or_else(PoisonError::into_inner);
        if usage.len() >= MAX_USAGE_ENTRIES {
            usage.retain(|_, known| is_recent(known));
        }

        usage.insert(key, KnownUsage { body_bytes, counted_at });
        Ok(body_bytes)
    }

    pub(super) async fn receive(
        &self,
        client: IpAddr,
        session: &Session,
        message: &Message,
        recipients: &[InboundRecipient],
        blocklist_zone: Option<&str>,
    ) -> Reply {
        let arrival = Arrival { client, session, message, recipients, blocklist_zone };
        match self.store(&arrival).await {
            Ok(Ok(())) => {
                metrics::MESSAGES.add_for(&["accepted"], 1);
                metrics::BYTES.add(message.body.len() as u64);
                (self.services.wake_actions)();
                shared::ACCEPTED
            }
            Ok(Err(refused)) => {
                if let Some(reason) = refused.reason {
                    metrics::TRANSACTIONS_REFUSED.add_for(&[reason], 1);
                }

                metrics::MESSAGES.add_for(&[refused.outcome], 1);
                refused.reply
            }
            Err(error) => {
                metrics::MESSAGES.add_for(&["rejected_other"], 1);
                shared::to_failure(self.services.log.as_ref(), LOG_SOURCE, "message could not be stored", &error)
            }
        }
    }

    async fn store(&self, arrival: &Arrival<'_>) -> Result<Result<(), Refused>> {
        let message = arrival.message;
        if let Err(refused) = self.check_size(arrival) {
            return Ok(Err(refused));
        }

        let analysis = HeaderAnalysis::of(&message.body, &self.options.own_ids(), &self.services.hop_marker);
        if let Some(reply) = structural_problem(&analysis) {
            return Ok(Err(Refused::other(reply)));
        }

        let Some(slot) = self.slots.try_acquire(arrival.client) else {
            return Ok(Err(Refused::because("no_verification_slot", "rejected_busy", replies::BUSY)));
        };
        let client = InboundClient {
            address: arrival.client,
            helo: arrival.session.client_name.as_deref().unwrap_or_default(),
            mail_from: message.envelope.sender.as_str(),
        };
        let (verification, spam) =
            tokio::join!(self.verifier.verify(client, &message.body, &analysis), self.check_spam(arrival));
        drop(slot);
        self.observe(arrival, &verification);

        let actions: Vec<InboundDmarcAction> = arrival.recipients.iter().map(InboundRecipient::dmarc_action).collect();
        let decision = decide(verification.dmarc, &actions);
        if let Some(refusal) = decision.refusal {
            return Ok(Err(refused_by_dmarc(refusal, &verification)));
        }
        if let Some(refused) = spam.and_then(|spam| refused_as_spam(spam.action)) {
            return Ok(Err(refused));
        }

        let places = distinct_places(arrival.recipients);
        let linked = distinct_linked_addresses(arrival.recipients);
        let copies = if !linked.is_empty() {
            1 + linked.len()
        } else if !places.is_empty() {
            COPIES_WHILE_DELIVERING
        } else {
            [true, false].iter().filter(|flagged| decision.is_flagged.contains(flagged)).count()
        };
        let added = message.received_header.len() + verification.header_field.len() + ADDED_FIELDS_ALLOWANCE;
        let Some(_memory) = arrival.session.reserve_memory((copies * (message.body.len() + added)) as u64) else {
            return Ok(Err(Refused::other(shared::STORAGE_FULL)));
        };
        let fails_dmarc = decision.is_flagged.contains(&true);
        let copies = if !linked.is_empty() {
            let mail = self.arrived_mail(arrival, &analysis, &verification, fails_dmarc, spam)?;
            self.hold(arrival, &mail, &verification.auth, &linked).await?;
            linked.len()
        } else if places.is_empty() {
            let drafts = self.drafts(arrival, &analysis, &verification, &decision);
            let copies = drafts.len();
            self.services.storage.inbound.accept(drafts).await?;
            copies
        } else {
            let mail = self.arrived_mail(arrival, &analysis, &verification, fails_dmarc, spam)?;
            match self.services.mailboxes.deliver(&mail, &places).await? {
                Ok(copies) => copies,
                Err(refusal) => return Ok(Err(refused_by_company(refusal))),
            }
        };
        self.log_acceptance(arrival, copies, &verification.auth);
        Ok(Ok(()))
    }

    fn observe(&self, arrival: &Arrival<'_>, verification: &InboundVerification) {
        if let (Some(observer), Some(evaluation)) = (&self.services.dmarc_observer, &verification.shown) {
            let sender = arrival.message.envelope.sender.as_str();
            let domain = sender.rsplit_once('@').map_or(evaluation.from_domain.as_str(), |(_, domain)| domain);
            observer.note(arrival.message.received_at, arrival.client, domain, evaluation);
        }
    }

    pub(super) async fn receive_reports(&self, message: &Message, tenant_id: Uuid) -> Reply {
        let config = &self.services.storage.config;
        let mut stored = 0;
        for report in reports_in(&message.body) {
            match dmarc_reports::reader::store(config, tenant_id, &report, message.received_at).await {
                Ok(is_new) => stored += usize::from(is_new),
                Err(error) => {
                    let text = "a DMARC report could not be stored";
                    return shared::to_failure(self.services.log.as_ref(), LOG_SOURCE, text, &error);
                }
            }
        }

        metrics::MESSAGES.add_for(&[if stored > 0 { "dmarc_report" } else { "dmarc_report_unusable" }], 1);
        shared::ACCEPTED
    }

    async fn hold(
        &self,
        arrival: &Arrival<'_>,
        mail: &ArrivedMail,
        auth: &InboundAuthResults,
        linked: &[(&InboundRecipient, &LinkedAddress)],
    ) -> Result<()> {
        let gateway = &self.services.gateway;
        let auth = cleaned(auth);
        let mut drafts = Vec::with_capacity(linked.len());
        for (recipient, LinkedAddress { link, address }) in linked {
            let domain = recipient.domain.configuration.domain_name.as_str();
            let to = MailToHold { link, domain, recipient: address };
            drafts.push(gateway.sealed_draft(mail, &to, new_draft(arrival, recipient, &auth))?);
        }

        self.services.storage.inbound.accept(drafts).await?;
        gateway_metrics::HELD.add(linked.len() as u64);
        for (_, linked) in linked {
            gateway.wake(linked.link.id);
        }

        Ok(())
    }

    async fn check_spam(&self, arrival: &Arrival<'_>) -> Option<SpamVerdict> {
        let filter = self.services.spam_filter.as_ref()?;
        let to_readers = arrival.recipients.iter().filter(|recipient| recipient.is_for_a_reader());
        let recipients: Vec<_> = to_readers.map(|recipient| recipient.address.as_str()).collect();
        if recipients.is_empty() {
            return None;
        }

        let scanned = ScannedMail {
            client: arrival.client,
            helo: arrival.session.client_name.as_deref().unwrap_or_default(),
            sender: arrival.message.envelope.sender.as_str(),
            recipients: &recipients,
            message: &arrival.message.body,
        };
        filter.check(scanned).await
    }

    fn arrived_mail(
        &self,
        arrival: &Arrival<'_>,
        analysis: &HeaderAnalysis,
        verification: &InboundVerification,
        fails_dmarc: bool,
        spam: Option<SpamVerdict>,
    ) -> Result<ArrivedMail> {
        let message = arrival.message;
        let is_listed = arrival.blocklist_zone.is_some() && self.options.blocklist_action == BlocklistAction::Flag;
        let spam_reason = if fails_dmarc {
            Some(SpamReason::Dmarc)
        } else if spam.is_some_and(|spam| spam.action == SpamAction::PutIntoSpam) {
            Some(SpamReason::Filter)
        } else {
            is_listed.then_some(SpamReason::Blocklist)
        };
        let verdict = ReceivedVerdict::new(&cleaned(&verification.auth), spam, spam_reason);
        let mut added = message.received_header.clone();
        added.extend_from_slice(verification.header_field.as_bytes());
        let composed = analysis.compose(&added, &message.body);
        let mut editor = MessageHeaderEditor::new(&composed);
        editor.remove(header_names::RETURN_PATH).map_err(ServerError::of)?;
        let return_path = format!("<{}>", message.envelope.sender.as_str());
        editor.prepend(header_names::RETURN_PATH, &return_path, true).map_err(ServerError::of)?;
        Ok(ArrivedMail {
            content: MailContent::read(editor.to_bytes().into()),
            received_at: message.received_at,
            is_spam: spam_reason.is_some(),
            verdict_json: Some(json_of(&verdict)),
            envelope: ArrivedEnvelope {
                sender: message.envelope.sender.as_str().to_lowercase(),
                remote_address: arrival.client.to_string(),
                helo: arrival.session.client_name.as_deref().map(clean),
                tls_used: arrival.session.tls.is_some(),
                auth: cleaned(&verification.auth),
            },
        })
    }

    fn check_size(&self, arrival: &Arrival<'_>) -> Result<(), Refused> {
        let size = arrival.message.body.len() as u64;
        let smallest_limit = arrival.recipients.iter().map(InboundRecipient::max_message_bytes).min();
        if smallest_limit.is_some_and(|limit| size > limit) {
            return Err(Refused { outcome: "rejected_size", reason: None, reply: replies::MESSAGE_TOO_BIG });
        }

        let copies = distinct_addresses(arrival.recipients).count().max(1) as u64;
        if size > self.options.max_transaction_bytes / copies {
            return Err(Refused::because("budget", "rejected_size", replies::TOO_MANY_RECIPIENTS_FOR_SIZE));
        }

        Ok(())
    }

    fn drafts(
        &self,
        arrival: &Arrival<'_>,
        analysis: &HeaderAnalysis,
        verification: &InboundVerification,
        decision: &DmarcDecision,
    ) -> Vec<InboundMessageDraft> {
        let reputation = arrival
            .blocklist_zone
            .filter(|_| self.options.blocklist_action == BlocklistAction::Flag)
            .map(|zone| format!("X-EggMail-Reputation: dnsbl={}\r\n", safe_text(zone)))
            .unwrap_or_default();
        let compose = |is_flagged: bool| {
            let flag = if is_flagged { FLAG_FIELD } else { "" };
            let mut added = arrival.message.received_header.clone();
            added.extend_from_slice(format!("{}{flag}{reputation}", verification.header_field).as_bytes());
            Bytes::from(analysis.compose(&added, &arrival.message.body))
        };
        let copy_for = |is_flagged: bool| decision.is_flagged.contains(&is_flagged).then(|| compose(is_flagged));
        let (flagged, plain) = (copy_for(true).unwrap_or_default(), copy_for(false).unwrap_or_default());
        let auth = cleaned(&verification.auth);
        let to_draft = |(index, recipient): (usize, &InboundRecipient)| {
            let Destination::Route { route_id, action_kind } = recipient.destination else {
                return None;
            };
            let is_flagged = decision.is_flagged[index];
            Some(InboundMessageDraft {
                subject: analysis.subject.clone(),
                disposition: if is_flagged { InboundDmarcDisposition::Flagged } else { InboundDmarcDisposition::None },
                route_id,
                action_kind,
                raw: if is_flagged { flagged.clone() } else { plain.clone() },
                ..new_draft(arrival, recipient, &auth)
            })
        };
        distinct_addresses(arrival.recipients).filter_map(to_draft).collect()
    }

    fn log_acceptance(&self, arrival: &Arrival<'_>, copies: usize, auth: &InboundAuthResults) {
        let log = &self.services.log;
        if log.is_enabled(LogLevel::Debug) {
            let (spf, dkim, dmarc) = (auth.spf.name(), auth.dkim.name(), auth.dmarc.name());
            let (client, size) = (arrival.client, arrival.message.body.len());
            let results = format!("spf={spf} dkim={dkim} dmarc={dmarc} arc={}", auth.arc.name());
            let message = format!("message accepted from {client}: {copies} recipient(s), {size} bytes, {results}");
            log.write(LogLevel::Debug, LOG_SOURCE, &message, None);
        }
    }

    fn warn_about_internal_clients(&self) {
        let clock = &self.services.clock;
        let mut last_warning = self.last_warning.lock().unwrap_or_else(PoisonError::into_inner);
        if last_warning.is_none_or(|last| clock.elapsed_since(last) > TIME_BETWEEN_WARNINGS) {
            *last_warning = Some(clock.monotonic());
            self.services.log.write(LogLevel::Warning, LOG_SOURCE, INTERNAL_CLIENTS, None);
        }
    }
}

fn structural_problem(analysis: &HeaderAnalysis) -> Option<Reply> {
    match analysis.problem {
        Some(HeaderProblem::StartsWithWhiteSpace) => Some(replies::STARTS_WITH_WHITE_SPACE),
        Some(HeaderProblem::TooLarge) => Some(replies::HEADERS_TOO_LARGE),
        Some(HeaderProblem::TooManyFromDomains) => Some(replies::TOO_MANY_FROM_ADDRESSES),
        None => (analysis.received_count > MAX_RECEIVED_FIELDS).then_some(replies::TOO_MANY_HOPS),
    }
}

fn refused_by_dmarc(refusal: Refusal, verification: &InboundVerification) -> Refused {
    match refusal {
        Refusal::Rejected => {
            let shown = verification.shown.as_ref();
            let domain = shown.map_or("the sender", |evaluation| evaluation.from_domain.as_str());
            let text = format!("Rejected by the DMARC policy of {}", safe_text(domain));
            Refused::because("dmarc", "rejected_dmarc", Reply::new(550, Some("5.7.1"), text))
        }
        Refusal::NoUsableFrom => Refused::because("dmarc", "rejected_dmarc", replies::NO_USABLE_FROM),
        Refusal::TryLater => {
            Refused::because("verification_temperror", "rejected_verification", replies::AUTHENTICATION_TRY_LATER)
        }
    }
}

fn refused_as_spam(action: SpamAction) -> Option<Refused> {
    match action {
        SpamAction::Refuse => Some(Refused::because("spam", "rejected_spam", replies::REFUSED_AS_SPAM)),
        SpamAction::TryLater => Some(Refused::because("spam_try_later", "rejected_spam", replies::SPAM_TRY_LATER)),
        SpamAction::Deliver | SpamAction::PutIntoSpam => None,
    }
}

fn new_draft(arrival: &Arrival<'_>, recipient: &InboundRecipient, auth: &InboundAuthResults) -> InboundMessageDraft {
    let (message, configuration) = (arrival.message, &recipient.domain.configuration);
    InboundMessageDraft {
        id: ids::new_id_at(message.received_at),
        tenant_id: configuration.tenant_id,
        domain_id: configuration.domain_id,
        domain: configuration.domain_name.clone(),
        received_at: message.received_at,
        remote_address: arrival.client.to_string(),
        helo: arrival.session.client_name.as_deref().map(clean),
        tls_used: arrival.session.tls.is_some(),
        envelope_from: message.envelope.sender.as_str().to_lowercase(),
        envelope_to: recipient.address.clone(),
        subject: None,
        auth: auth.clone(),
        disposition: InboundDmarcDisposition::None,
        route_id: None,
        action_kind: InboundActionKind::Store,
        raw: Bytes::new(),
        note: None,
    }
}

fn distinct_linked_addresses(recipients: &[InboundRecipient]) -> Vec<(&InboundRecipient, &LinkedAddress)> {
    let mut distinct: Vec<(&InboundRecipient, &LinkedAddress)> = Vec::new();
    for recipient in recipients {
        if let Some(linked) = recipient.linked_address()
            && distinct.iter().all(|(_, known)| known.address != linked.address)
        {
            distinct.push((recipient, linked));
        }
    }

    distinct
}

fn distinct_places(recipients: &[InboundRecipient]) -> Vec<LocalPlace> {
    let mut places: Vec<LocalPlace> = Vec::new();
    for place in recipients.iter().filter_map(InboundRecipient::local_place) {
        if places.iter().all(|known| known.id() != place.id()) {
            places.push(place);
        }
    }

    places
}

fn refused_by_company(refusal: LocalRefusal) -> Refused {
    match refusal {
        LocalRefusal::NotAccepted(text) => {
            Refused::because("company_rule", "rejected_by_company", Reply::new(550, Some("5.7.1"), text))
        }
        LocalRefusal::TryLater => {
            Refused::because("virus_scan_unavailable", "rejected_busy", replies::VIRUS_SCAN_TRY_LATER)
        }
    }
}

fn distinct_addresses(recipients: &[InboundRecipient]) -> impl Iterator<Item = (usize, &InboundRecipient)> {
    recipients
        .iter()
        .enumerate()
        .filter(|(index, recipient)| recipients[..*index].iter().all(|earlier| earlier.address != recipient.address))
}

fn cleaned(auth: &InboundAuthResults) -> InboundAuthResults {
    InboundAuthResults {
        spf_domain: auth.spf_domain.as_deref().map(clean),
        dkim_domain: auth.dkim_domain.as_deref().map(clean),
        dmarc_policy: auth.dmarc_policy.as_deref().map(clean),
        ..auth.clone()
    }
}

fn clean(text: &str) -> String {
    let visible = text.chars().map(|character| if character.is_control() { '?' } else { character });
    visible.take(MAX_STORED_TEXT).collect()
}

pub(super) fn safe_text(text: &str) -> String {
    let is_safe = |character: char| character.is_ascii_alphanumeric() || matches!(character, '.' | '-');
    let safe = text.chars().map(|character| if is_safe(character) { character } else { '_' });
    safe.take(MAX_SAFE_TEXT).collect()
}
