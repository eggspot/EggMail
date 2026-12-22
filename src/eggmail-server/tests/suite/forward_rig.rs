use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use eggmail_auth::arc::{ArcChainResult, ArcSealer, ArcSealerOptions, ArcValidator, ArcValidatorOptions, SealOutcome};
use eggmail_core::{SecretProtector, SecretPurpose, ids};
use eggmail_dkim::{SigningKey, dns_record};
use eggmail_dns::DnsResolver;
use eggmail_dsn::{ForwardHopMarker, SenderRewriter};
use eggmail_mime::HeaderList;
use eggmail_server::inbound::actions::arc_sealers::ArcSealers;
use eggmail_server::inbound::actions::forwarder::MAX_ARC_INSTANCES;
use eggmail_server::inbound::actions::{
    ActionResult, ForwardAction, Forwarder, ForwarderOptions, ForwarderServices,
};
use eggmail_storage::records::{
    ClaimedDelivery, DkimKey, InboundActionKind, InboundMessage, InboundRoute, InboundVerdict,
};
use eggmail_testkit::{PlainSecrets, StaticDns};
use uuid::Uuid;

use crate::action_rig::{DOMAIN, Inbox};
use crate::intake_rig::{BOUNCE_DOMAIN, key_ring};
use crate::settings_rig::valid;
use crate::stores::TestStore;

pub(crate) const AUTHSERV_ID: &str = "egg.test";
pub(crate) const SELECTOR: &str = "s1";
const MAX_AGE_DAYS: u16 = 21;

#[derive(Default)]
pub(crate) struct ForwardSetup<'a> {
    pub(crate) settings: Vec<(&'a str, &'a str)>,
    pub(crate) targets: &'a [&'a str],
    pub(crate) arc_timeout: Option<Duration>,
    pub(crate) resolver: Option<Arc<dyn DnsResolver>>,
}

pub(crate) struct ForwardRig {
    pub(crate) inbox: Inbox,
    pub(crate) dns: Arc<StaticDns>,
    pub(crate) rewriter: SenderRewriter,
    pub(crate) hop_marker: ForwardHopMarker,
    pub(crate) forwarder: Arc<Forwarder>,
    pub(crate) wakes: Arc<AtomicUsize>,
}

pub(crate) fn foreign_mail() -> String {
    mail_by("alice@sender.test", "")
}

pub(crate) fn mail_by(from: &str, more_headers: &str) -> String {
    format!(
        "Received: by egg.test\r\nFrom: Alice <{from}>\r\nTo: support@example.com\r\nSubject: Hi\r\n\
         {more_headers}\r\nbody\r\n"
    )
}

pub(crate) fn fields_of(message: &str, name: &str) -> Vec<String> {
    let headers = HeaderList::parse(message.as_bytes());
    let fields = headers.iter().filter(|header| header.name_is(name));
    fields.map(|header| header.value().split_whitespace().collect::<Vec<_>>().join(" ")).collect()
}

impl ForwardRig {
    pub(crate) async fn start(store: TestStore) -> Self {
        Self::start_with(store, ForwardSetup::default()).await
    }

    pub(crate) async fn start_to(store: TestStore, targets: &[&str]) -> Self {
        Self::start_with(store, ForwardSetup { targets, ..ForwardSetup::default() }).await
    }

    pub(crate) async fn start_with(store: TestStore, setup: ForwardSetup<'_>) -> Self {
        let mut inbox = Inbox::open(store, InboundActionKind::Forward).await;
        if !setup.targets.is_empty() {
            inbox.route = inbox.change_route(|route| route.forward_to = owned(setup.targets)).await;
        }

        let mut values = vec![("Inbound:Enabled", "true"), ("Hostname", "mx.egg.test")];
        values.push(("Delivery:BounceDomain", BOUNCE_DOMAIN));
        values.extend(&setup.settings);
        let options = ForwarderOptions::of_settings(&valid(&values), AUTHSERV_ID);
        let options =
            ForwarderOptions { arc_timeout: setup.arc_timeout.unwrap_or(options.arc_timeout), ..options };
        let ring = key_ring();
        let rewriter = || SenderRewriter::new(Arc::clone(&ring), MAX_AGE_DAYS).expect("a usable age");
        let dns = Arc::new(StaticDns::default());
        let resolver = setup.resolver.unwrap_or_else(|| dns.clone());
        let limits = ArcValidatorOptions { max_instances: MAX_ARC_INSTANCES, ..ArcValidatorOptions::default() };
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let services = ForwarderServices {
            storage: Arc::clone(&inbox.store.storage),
            rewriter: rewriter(),
            hop_marker: ForwardHopMarker::new(Arc::clone(&ring)),
            arc_validator: ArcValidator::new(resolver, limits),
            arc_sealers: sealers_of(&inbox.store),
            clock: inbox.store.clock.clone(),
            log: inbox.store.log.clone(),
            wake_delivery: Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
            }),
        };
        let (rewriter, hop_marker) = (rewriter(), ForwardHopMarker::new(Arc::clone(&ring)));
        let forwarder = Arc::new(Forwarder::new(services, options));
        Self { inbox, dns, rewriter, hop_marker, forwarder, wakes }
    }

    pub(crate) async fn forward(&self, message: &InboundMessage, raw: &str) -> ActionResult {
        let route = self.inbox.store.config.inbound_route(self.inbox.tenant.id, self.inbox.route.id).await;
        let route = route.expect("the routes are readable").expect("a known route");
        self.forward_by(&route, message, raw).await
    }

    async fn forward_by(&self, route: &InboundRoute, message: &InboundMessage, raw: &str) -> ActionResult {
        let raw = Bytes::copy_from_slice(raw.as_bytes());
        self.forwarder.forward(message, route, &raw).await.expect("the storage answers")
    }

    pub(crate) async fn receive_and_forward(&self, raw: &str) -> ActionResult {
        let message = self.inbox.receive(raw).await;
        self.forward(&message, raw).await
    }

    pub(crate) async fn receive_judged(&self, raw: &str, dmarc: InboundVerdict) -> InboundMessage {
        self.inbox.receive_as(raw, |draft| draft.auth.dmarc = dmarc).await
    }

    pub(crate) async fn forward_judged(&self, raw: &str, dmarc: InboundVerdict) -> ActionResult {
        let message = self.receive_judged(raw, dmarc).await;
        self.forward(&message, raw).await
    }

    pub(crate) async fn queued_copy(&self, result: &ActionResult) -> String {
        self.inbox.store.queued_message(copy_in(result)).await
    }

    pub(crate) async fn copy_of(&self, raw: &str) -> String {
        let result = self.receive_and_forward(raw).await;
        self.queued_copy(&result).await
    }

    pub(crate) async fn deliveries(&self) -> Vec<ClaimedDelivery> {
        self.inbox.store.claim_deliveries().await
    }

    pub(crate) async fn recipients(&self) -> Vec<String> {
        self.deliveries().await.iter().map(|delivery| delivery.recipient.to_string()).collect()
    }

    pub(crate) async fn add_signing_key(&self) -> SigningKey {
        let key = SigningKey::generate().expect("a key can be made");
        let public_key_base64 = key.public_key_base64().expect("a public key");
        self.dns.txt(&dns_record::name(DOMAIN, SELECTOR), &dns_record::value(&public_key_base64));
        let encoded = key.to_der().expect("the key can be written");
        let private_key_protected = PlainSecrets.protect(&encoded, SecretPurpose::DkimKey).expect("a protected key");
        let stored = DkimKey {
            id: ids::new_id(),
            domain_id: self.inbox.domain.id,
            selector: SELECTOR.to_owned(),
            private_key_protected,
            public_key_base64,
            created_at: self.inbox.store.now(),
            active: true,
            retired_at: None,
        };
        self.inbox.store.config.add_dkim_key(&stored).await.expect("the key is saved");
        key
    }

    pub(crate) async fn sealed_by(&self, sealer: &ArcSealer, message: &str, chain: &ArcChainResult) -> String {
        let results = "relay.test; spf=pass".parse().expect("readable results");
        match sealer.seal(message.as_bytes(), &results, chain) {
            Ok(SealOutcome::Sealed { headers, .. }) => {
                format!("{}{message}", String::from_utf8(headers).expect("header fields are ASCII"))
            }
            other => panic!("the message is not sealed: {other:?}"),
        }
    }

    pub(crate) fn sealer(&self, key: SigningKey, domain: &str) -> ArcSealer {
        let options = ArcSealerOptions::new(domain, SELECTOR);
        ArcSealer::new(options, key, self.inbox.store.clock.clone()).expect("usable options")
    }
}

pub(crate) fn sealers_of(store: &TestStore) -> ArcSealers {
    ArcSealers::new(store.config.clone(), Arc::new(PlainSecrets), store.clock.clone())
}

pub(crate) fn copy_in(result: &ActionResult) -> Uuid {
    result.forward_message_id().unwrap_or_else(|| panic!("the message is not forwarded: {result:?}"))
}

fn owned(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_owned()).collect()
}
