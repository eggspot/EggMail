use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::Jitter;
use eggmail_core::https::HttpsError;
use eggmail_dns::{AddressPreference, MxResolverOptions};
use eggmail_policy::ThrottleOptions;
use eggmail_smtp_client::{ClientOptions, PoolLimits};
use eggmail_storage::records::{MessageEvent, MessageEventType, QueueStatistics, TlsInfo};
use eggmail_testkit::{
    CertificateRequest, FakeMailHost, HostBehaviour, IssuedCertificate, ManualClock, ScriptedHttps, StartTlsConduct,
    https_response,
};
use eggmail_tls::mta_sts::MtaStsOptions;
use eggmail_tls::reporting::{PolicyTotals, ReportLimits, TlsReportCollector};
use eggmail_tls::{
    DaneLookups, MtaStsFetcher, MtaStsPolicies, OutboundTlsPolicies, TlsLevel, TlsPreferences, TrustStore,
};
use time::macros::datetime;
use uuid::Uuid;

use crate::events_and_logs::add_endpoint;
use crate::rig::{HostPorts, MX_HOST, Mail, Rig, RigOptions, eventually};

const POLICY_FETCH_TIMEOUT: Duration = Duration::from_secs(1);
const EXACTLY_AS_PLANNED: f64 = 0.5;
const PROBE_DOMAIN: &str = "sentinel.example";

pub(crate) const BROKEN_HANDSHAKES: [StartTlsConduct; 4] = [
    StartTlsConduct::ClosesAfterItsReply,
    StartTlsConduct::AnswersInPlaintext,
    StartTlsConduct::LeavesDuringTheHandshake,
    StartTlsConduct::SendsDataBehindItsReply,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presented {
    Valid,
    Expired,
    ForAnotherName,
    FromAnUnknownAuthority,
}

#[derive(Default)]
pub(crate) struct LabOptions {
    pub(crate) preferences: TlsPreferences,
    pub(crate) client: ClientOptions,
    pub(crate) pool: PoolLimits,
    pub(crate) throttle: ThrottleOptions,
    pub(crate) address_preference: AddressPreference,
}

impl LabOptions {
    pub(crate) fn at_level(level: TlsLevel) -> Self {
        Self { preferences: TlsPreferences { level, ..TlsPreferences::default() }, ..Self::default() }
    }

    pub(crate) fn with_client(client: ClientOptions) -> Self {
        Self { client, ..Self::default() }
    }
}

pub(crate) struct Lab {
    pub(crate) rig: Rig,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) authority: IssuedCertificate,
    pub(crate) policy_server: Arc<ScriptedHttps>,
    pub(crate) ports: Arc<HostPorts>,
    reports: Arc<TlsReportCollector>,
}

impl Lab {
    pub(crate) async fn start(options: LabOptions) -> Self {
        let clock = Arc::new(ManualClock::starting_at(datetime!(2026-10-12 8:00 UTC)));
        let authority = CertificateRequest::for_authority("Test Authority").self_signed();
        let policy_server = ScriptedHttps::answering(|_| Err(HttpsError::Connection));
        let reports = Arc::new(TlsReportCollector::new(clock.clone(), ReportLimits::default()));
        let defaults = RigOptions::default();
        let fetcher = MtaStsFetcher::new(policy_server.clone()).with_timeout(POLICY_FETCH_TIMEOUT);
        let dns = defaults.dns.clone();
        let mta_sts = MtaStsPolicies::new(dns.clone(), fetcher, clock.clone(), MtaStsOptions::default());
        let tls = OutboundTlsPolicies::new(Some(Arc::new(mta_sts)), Some(DaneLookups::new(dns)));
        let ports = Arc::clone(&defaults.ports);
        let rig = Rig::start(RigOptions {
            clock: clock.clone(),
            jitter: Jitter::fixed(EXACTLY_AS_PLANNED),
            client: options.client,
            pool: options.pool,
            trust: TrustStore::trusting([authority.encoded.as_slice()]),
            throttle: options.throttle,
            preferences: options.preferences,
            mx: MxResolverOptions { address_preference: options.address_preference, ..defaults.mx },
            tls,
            tls_reports: Some(Arc::clone(&reports)),
            ..defaults
        })
        .await;
        Self { rig, clock, authority, policy_server, ports, reports }
    }

    pub(crate) async fn with_host(options: LabOptions, behaviour: HostBehaviour) -> (Self, FakeMailHost) {
        let lab = Self::start(options).await;
        let host = FakeMailHost::start(MX_HOST, behaviour).await;
        lab.ports.set(MX_HOST, host.port());
        (lab, host)
    }

    pub(crate) async fn with_default_host() -> (Self, FakeMailHost) {
        Self::with_host(LabOptions::default(), HostBehaviour::default()).await
    }

    pub(crate) async fn add_host(&self, name: &str, behaviour: HostBehaviour) -> FakeMailHost {
        self.add_host_at("127.0.0.1", name, behaviour).await
    }

    pub(crate) async fn add_host_at(&self, address: &str, name: &str, behaviour: HostBehaviour) -> FakeMailHost {
        let bound_to: IpAddr = address.parse().expect("an IP address");
        let host = FakeMailHost::start_at(bound_to, name, behaviour).await;
        self.ports.set(name, host.port());
        self.rig.dns.address(name, address);
        host
    }

    pub(crate) fn certificate_for(&self, name: &str) -> IssuedCertificate {
        CertificateRequest::for_hosts(&[name]).signed_by(&self.authority)
    }

    pub(crate) async fn with_tls_host(options: LabOptions, presented: Presented) -> (Self, FakeMailHost) {
        let (lab, host) = Self::with_host(options, HostBehaviour::default()).await;
        lab.present(&host, presented);
        (lab, host)
    }

    pub(crate) fn present(&self, host: &FakeMailHost, presented: Presented) {
        let request = CertificateRequest::for_hosts(&[MX_HOST]);
        let certificate = match presented {
            Presented::Valid => self.certificate_for(MX_HOST),
            Presented::Expired => {
                let request = request.valid(datetime!(2026-08-01 0:00 UTC), datetime!(2026-10-10 0:00 UTC));
                request.signed_by(&self.authority)
            }
            Presented::ForAnotherName => self.certificate_for("mail.somebody-else.example"),
            Presented::FromAnUnknownAuthority => {
                request.signed_by(&CertificateRequest::for_authority("Some Other Authority").self_signed())
            }
        };
        host.change(|behaviour| behaviour.certificates = Some(certificate.for_server()));
    }

    pub(crate) fn publish_mta_sts(&self, id: &str, mode: &str, mx_patterns: &[&str]) {
        self.rig.dns.remove("_mta-sts.dest.example").txt("_mta-sts.dest.example", &format!("v=STSv1; id={id}"));
        let patterns: String = mx_patterns.iter().map(|pattern| format!("mx: {pattern}\r\n")).collect();
        let policy = format!("version: STSv1\r\nmode: {mode}\r\n{patterns}max_age: 86400\r\n");
        self.policy_server.answer_with(move |_| Ok(https_response(200, "text/plain", policy.as_str())));
    }

    pub(crate) fn reported_policies(&self) -> Vec<PolicyTotals> {
        let domains = self.reports.snapshot().into_iter().filter(|totals| totals.domain == "dest.example");
        domains.flat_map(|totals| totals.policies).collect()
    }

    pub(crate) fn reported_policy(&self) -> PolicyTotals {
        let mut policies = self.reported_policies();
        assert_eq!(policies.len(), 1, "{policies:?}");
        policies.remove(0)
    }

    pub(crate) fn advance(&self, by: Duration) {
        self.clock.advance(by);
        self.rig.engine.wake();
    }

    pub(crate) async fn deliver(&self, recipient: &str) -> MessageEvent {
        self.rig.deliver_to(&[recipient]).await
    }

    pub(crate) async fn deliver_over_tls(&self, recipient: &str) -> TlsInfo {
        self.deliver(recipient).await.tls.expect("the details of the session")
    }

    pub(crate) async fn defer(&self, recipient: &str) -> (Uuid, MessageEvent) {
        let message_id = self.rig.send_to(&[recipient]).await;
        let deferred = self.rig.event(message_id, MessageEventType::Deferred).await;
        assert!(!self.has_ended(message_id).await);
        (message_id, deferred)
    }

    pub(crate) async fn retry_wait(&self, message_id: Uuid, deferrals: usize) -> Duration {
        self.rig.wait_for(message_id, MessageEventType::Deferred, deferrals).await;
        let is_released = async || {
            let QueueStatistics { leased, deferred, .. } = self.rig.queue().await;
            leased == 0 && deferred > 0
        };
        eventually("released from its lease", is_released).await;
        let due_at = self.rig.queue().await.oldest_due_at.expect("a next attempt");
        (due_at - self.rig.now()).try_into().expect("a wait in the future")
    }

    pub(crate) async fn retry(&self, message_id: Uuid) -> Duration {
        let wait = self.retry_wait(message_id, 1).await;
        self.advance(wait);
        wait
    }

    pub(crate) async fn retry_and_deliver(&self, message_id: Uuid) -> MessageEvent {
        self.retry(message_id).await;
        self.rig.event(message_id, MessageEventType::Delivered).await
    }

    pub(crate) async fn advance_until_delivered(&self, message_id: Uuid, recipients: usize, step: Duration) {
        let delivered = async || {
            let events = self.rig.events(message_id).await;
            events.iter().filter(|event| event.event_type == MessageEventType::Delivered).count()
        };
        eventually("delivered while time passes", async || {
            let is_delivered = delivered().await >= recipients;
            if !is_delivered {
                self.advance(step);
            }

            is_delivered
        })
        .await;
    }

    pub(crate) async fn settle(&self) {
        let is_known = self.rig.remote.messages().iter().any(|message| message.recipients[0].ends_with(PROBE_DOMAIN));
        if !is_known {
            self.rig.add_hosts(PROBE_DOMAIN, &[(10, "mx.sentinel.example")]);
        }

        self.rig.deliver_to(&["probe@sentinel.example"]).await;
    }

    pub(crate) async fn has_ended(&self, message_id: Uuid) -> bool {
        self.rig.has_event(message_id, MessageEventType::Delivered).await
            || self.rig.has_event(message_id, MessageEventType::Bounced).await
    }

    pub(crate) async fn may_have_arrived_twice(&self, message_id: Uuid) -> bool {
        self.rig.has_event(message_id, MessageEventType::PossibleDuplicate).await
    }

    pub(crate) async fn bounce(&self, mail: Mail) -> MessageEvent {
        let message_id = self.rig.send(mail).await;
        let bounced = self.rig.event(message_id, MessageEventType::Bounced).await;
        assert!(!self.rig.has_event(message_id, MessageEventType::Deferred).await);
        bounced
    }

    pub(crate) async fn subscribe_to_everything(&self) {
        add_endpoint(&self.rig, "*").await;
    }

    pub(crate) async fn queued_payloads(&self) -> Vec<String> {
        let (due_at, lease) = (self.rig.now() + Duration::from_secs(1), Duration::from_secs(60));
        let claimed = self.rig.storage().webhooks.claim("test", 100, due_at, lease).await;
        claimed.expect("the outbox is readable").into_iter().map(|item| item.payload_json).collect()
    }
}
