use std::error::Error;
use std::sync::Arc;

use eggmail_core::log::LogLevel;
use eggmail_dsn::BounceTokens;
use eggmail_policy::{SenderPolicy, SenderPolicyOptions};
use eggmail_smtp_server::{MailGate, ServerOptions, SmtpServer};
use rustls::server::ResolvesServerCert;

use super::{AddressSigning, Changes, RuntimeParts, Wakes};
use crate::bounces::{BounceAddresses, BounceMailbox, BounceProcessor, processor};
use crate::dmarc_reports::DmarcObserver;
use crate::error::{Result, ServerError};
use crate::gateway::Gateway;
use crate::inbound::rate_limiter::{InboundRateLimiter, MAX_ENTRIES};
use crate::inbound::{InboundConfiguration, InboundReceiveOptions, InboundReceiver, InboundServices};
use crate::ingest::listeners::listener_options;
use crate::ingest::{Ingest, IngestServices, MailSubmission, Wake};
use crate::mailboxes::delivery::MailboxDelivery;
use crate::security::auth_throttle::{self, AuthThrottle, AuthThrottleOptions, SharedFailures};
use crate::spam_filter::SpamFilter;
use crate::submission::{SubmissionOptions, Submitter};

const STARTUP_SOURCE: &str = "startup";
const AUTH_SOURCE: &str = "auth";
const INBOUND_IS_ON: &str = "Inbound mail is on: the port-25 listener receives mail for the domains tenants enabled. \
    SPF and the per-address limits need the real client address: publish the port without source NAT (see the Inbound \
    mail section of the operations guide); the server warns once an hour if connections look internal.";
const COUNTED_PER_PROCESS: &str =
    "failed logins are counted per process until the failed-login digest key can be stored";

pub struct Inbound {
    pub receiver: Arc<InboundReceiver>,
    pub configuration: Arc<InboundConfiguration>,
    pub rate_limiter: Arc<InboundRateLimiter>,
}

pub struct Intake {
    pub submitter: Arc<Submitter>,
    pub throttle: Arc<AuthThrottle>,
    pub bounces: Arc<BounceMailbox>,
    pub inbound: Option<Inbound>,
    gateway: Arc<Gateway>,
    wake_delivery: Wake,
}

pub(super) struct IntakeServices<'a> {
    pub(super) signing: &'a AddressSigning,
    pub(super) receive_options: Arc<InboundReceiveOptions>,
    pub(super) changes: &'a Changes,
    pub(super) wakes: &'a Wakes,
    pub(super) mailboxes: MailboxDelivery,
    pub(super) gateway: Arc<Gateway>,
    pub(super) spam_filter: Option<Arc<SpamFilter>>,
    pub(super) dmarc_observer: Option<Arc<DmarcObserver>>,
}

impl Intake {
    pub(super) async fn build(parts: &RuntimeParts, services: IntakeServices<'_>) -> Result<Self> {
        let (changes, wakes) = (services.changes, services.wakes);
        let bounces = Arc::new(bounce_mailbox(parts, services.signing.tokens.clone()));
        let gateway = Arc::clone(&services.gateway);
        let is_inbound_enabled = parts.settings().inbound.enabled;
        let inbound = is_inbound_enabled.then(|| inbound(parts, services, Arc::clone(&bounces)));
        Ok(Self {
            submitter: Arc::new(submitter(parts, changes)?),
            throttle: Arc::new(auth_throttle(parts).await),
            bounces,
            inbound,
            gateway,
            wake_delivery: Arc::clone(&wakes.delivery),
        })
    }

    pub fn open_listeners(
        &self,
        parts: &RuntimeParts,
        certificates: Arc<dyn ResolvesServerCert>,
        mail_gate: MailGate,
        mail: MailSubmission,
    ) -> Result<SmtpServer> {
        let settings = parts.settings();
        let smtp = &settings.smtp;
        let options = ServerOptions {
            host_name: settings.host_name.clone(),
            max_message_size: smtp.max_message_size,
            max_recipients: smtp.max_recipients,
            max_connections: smtp.max_connections,
            max_connections_per_network: smtp.max_connections_per_network,
            max_memory: smtp.max_memory,
            offers_chunking: smtp.offers_chunking,
            offers_smtp_utf8: smtp.offers_smtp_utf8,
            certificates: Some(certificates),
            mail_gate,
            proxy_networks: smtp.trusted_proxies.clone(),
            listeners: listener_options(settings),
            ..ServerOptions::default()
        };
        let services = IngestServices {
            config: parts.config(),
            submitter: Arc::clone(&self.submitter),
            mail,
            gateway: Arc::clone(&self.gateway),
            throttle: Arc::clone(&self.throttle),
            bounces: Arc::clone(&self.bounces),
            max_recipients: smtp.max_recipients,
            wake_delivery: Arc::clone(&self.wake_delivery),
            log: Arc::clone(&parts.log),
        };
        let receiver = self.inbound.as_ref().map(|inbound| Arc::clone(&inbound.receiver));
        let ingest = Ingest::new(services, receiver);
        SmtpServer::start(options, ingest, Arc::clone(&parts.clock), Arc::clone(&parts.log)).map_err(ServerError::of)
    }
}

fn submitter(parts: &RuntimeParts, changes: &Changes) -> Result<Submitter> {
    let settings = parts.settings();
    let policy = SenderPolicy::new(SenderPolicyOptions {
        max_recipients_per_message: settings.smtp.max_recipients,
        ..SenderPolicyOptions::default()
    });
    let options = SubmissionOptions {
        max_message_bytes: usize::try_from(settings.smtp.max_message_size).unwrap_or(usize::MAX),
        ..SubmissionOptions::new(settings.host_name.as_str(), policy.map_err(ServerError::of)?)
    };
    Ok(Submitter::new(
        Arc::clone(&parts.storage),
        Arc::clone(&parts.clock),
        parts.tracer.clone(),
        Arc::clone(&changes.domains),
        Arc::clone(&changes.content_settings),
        options,
    ))
}

async fn auth_throttle(parts: &RuntimeParts) -> AuthThrottle {
    let shared = shared_failures(parts).await;
    AuthThrottle::new(Arc::clone(&parts.clock), Arc::clone(&parts.log), AuthThrottleOptions::default(), shared)
}

async fn shared_failures(parts: &RuntimeParts) -> Option<SharedFailures> {
    let coordination = parts.storage.coordination.clone()?;
    let warn = |message, error: Option<&(dyn Error + 'static)>| {
        parts.log.write(LogLevel::Warning, AUTH_SOURCE, message, error);
    };
    match auth_throttle::load_or_create_key(&parts.storage.config, &*parts.secrets, &*parts.clock).await {
        Ok(key) => Some(SharedFailures::new(coordination, &key)),
        Err(error) => {
            warn("could not read or create the failed-login digest key", Some(&error));
            warn(COUNTED_PER_PROCESS, None);
            None
        }
    }
}

fn bounce_mailbox(parts: &RuntimeParts, tokens: BounceTokens) -> BounceMailbox {
    let RuntimeParts { storage, clock, log, .. } = parts;
    let settings = parts.settings();
    let retention_warning = processor::retention_warning(
        settings.storage.history.mode,
        settings.storage.retention.metadata_days,
        settings.storage.queue.max_lifetime,
    );
    if let Some(warning) = retention_warning {
        log.write(LogLevel::Warning, STARTUP_SOURCE, &warning, None);
    }

    let bounce_domain = settings.delivery.bounce_domain.as_deref();
    BounceMailbox {
        addresses: BounceAddresses::new(bounce_domain, tokens.clone(), parts.config(), Arc::clone(clock)),
        processor: BounceProcessor::new(tokens, Arc::clone(storage), Arc::clone(clock), Arc::clone(log)),
    }
}

fn inbound(parts: &RuntimeParts, services: IntakeServices<'_>, bounces: Arc<BounceMailbox>) -> Inbound {
    let RuntimeParts { storage, clock, log, network, .. } = parts;
    let IntakeServices { signing, receive_options, changes, wakes, mailboxes, gateway, spam_filter, dmarc_observer } =
        services;
    let configuration = Arc::new(InboundConfiguration::new(
        parts.config(),
        Arc::clone(clock),
        Arc::clone(log),
        Arc::clone(&changes.inbound),
        Arc::clone(&receive_options),
    ));
    let rate_limiter = Arc::new(InboundRateLimiter::new(Arc::clone(clock), MAX_ENTRIES));
    let services = InboundServices {
        storage: Arc::clone(storage),
        configuration: Arc::clone(&configuration),
        rate_limiter: Arc::clone(&rate_limiter),
        dns: Arc::clone(&network.dns),
        bounces,
        rewriter: signing.rewriter.clone(),
        hop_marker: signing.hop_marker.clone(),
        clock: Arc::clone(clock),
        log: Arc::clone(log),
        wake_actions: Arc::clone(&wakes.inbound_actions),
        mailboxes,
        gateway,
        spam_filter,
        dmarc_observer,
        assumed_client: network.assumed_client,
    };
    log.write(LogLevel::Information, STARTUP_SOURCE, INBOUND_IS_ON, None);
    Inbound { receiver: Arc::new(InboundReceiver::new(services, receive_options)), configuration, rate_limiter }
}
