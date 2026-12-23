use std::net::IpAddr;
use std::sync::Arc;

use eggmail_core::SystemClock;
use eggmail_smtp_client::{ClientErrorKind, TlsSession};
use eggmail_smtp_protocol::Reply;
use eggmail_tls::policy::BlockedHost;
use eggmail_tls::reporting::{PolicyTotals, ReportLimits, ReportedPolicy, TlsReportCollector};
use eggmail_tls::{
    CertificateProblems, NegotiatedTls, PeerReport, PolicyType, TlsDecision, TlsFailure, TlsPolicyKind,
    TlsRequirements,
};

use super::TlsReports;
use crate::options::DeliveryOptions;

const RECEIVING: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));
const LOOPBACK: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
const PUBLIC: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 7));

struct Rig {
    collector: Arc<TlsReportCollector>,
    reports: TlsReports,
}

impl Rig {
    fn new() -> Self {
        Self::with(DeliveryOptions::new("egg.test"))
    }

    fn with(options: DeliveryOptions) -> Self {
        let collector = Arc::new(TlsReportCollector::new(Arc::new(SystemClock), ReportLimits::default()));
        let reports = TlsReports::new(Some(Arc::clone(&collector)), &options);
        Self { collector, reports }
    }

    fn record(&self, decision: &TlsDecision, session: Result<&TlsSession, &ClientErrorKind>) {
        self.reports.record_session(decision, RECEIVING, Some(LOOPBACK), session);
    }

    fn totals(&self) -> PolicyTotals {
        let mut domains = self.collector.snapshot();
        assert_eq!(1, domains.len());
        domains.remove(0).policies.remove(0)
    }

    fn only_failure(&self) -> TlsFailure {
        let totals = self.totals();
        assert_eq!((0, 1), (totals.successes, totals.failures));
        totals.failure_details[0].session.failure
    }
}

fn decision(policy_type: PolicyType) -> TlsDecision {
    TlsDecision {
        recipient_domain: "example.net".to_owned(),
        mx_host: "mx.example.net".to_owned(),
        kind: TlsPolicyKind::MtaStsEnforce,
        requirements: TlsRequirements::verified("mx.example.net"),
        blocked: None,
        tolerated_failure: None,
        reported_policy: ReportedPolicy { policy_type, ..ReportedPolicy::none() },
        reasons: Vec::new(),
    }
}

fn blocked() -> TlsDecision {
    let blocked = BlockedHost { failure: TlsFailure::ValidationFailure, reason: "MX not in policy" };
    TlsDecision { blocked: Some(blocked), ..decision(PolicyType::Sts) }
}

fn encrypted(is_accepted: bool, is_verified: bool, failure: Option<TlsFailure>) -> TlsSession {
    let peer = PeerReport {
        is_accepted,
        is_verified,
        failure,
        problems: CertificateProblems::default(),
        certificate: None,
        notes: Vec::new(),
    };
    let negotiated = NegotiatedTls { protocol: "TLSv1.3", cipher_suite: "TLS_AES_128_GCM_SHA256".to_owned() };
    TlsSession {
        negotiated: Some(negotiated),
        peer: Some(peer),
        was_offered: true,
        fell_back_to_plaintext: false,
    }
}

#[test]
fn a_domain_without_a_policy_is_not_reported() {
    let rig = Rig::new();
    rig.record(&decision(PolicyType::NoPolicyFound), Ok(&encrypted(true, true, None)));
    rig.reports.record_blocked(&TlsDecision { reported_policy: ReportedPolicy::none(), ..blocked() }, None);
    assert!(rig.collector.snapshot().is_empty());
}

#[test]
fn a_verified_session_is_a_success() {
    let rig = Rig::new();
    rig.record(&decision(PolicyType::Tlsa), Ok(&encrypted(true, true, None)));
    let totals = rig.totals();
    assert_eq!((1, 0), (totals.successes, totals.failures));
}

#[test]
fn a_session_that_could_not_be_encrypted_is_reported_with_the_matching_failure() {
    let refused = Reply::new(454, None, "TLS not available");
    let cases = [
        (ClientErrorKind::StartTlsNotOffered, TlsFailure::StarttlsNotSupported),
        (ClientErrorKind::StartTlsRefused(refused), TlsFailure::StarttlsNotSupported),
        (ClientErrorKind::DataBeforeHandshake, TlsFailure::ValidationFailure),
        (broken_handshake(None), TlsFailure::ValidationFailure),
        (broken_handshake(Some(TlsFailure::CertificateHostMismatch)), TlsFailure::CertificateHostMismatch),
    ];
    for (error, expected) in cases {
        let rig = Rig::new();
        rig.record(&decision(PolicyType::Sts), Err(&error));
        assert_eq!(expected, rig.only_failure(), "{error:?}");
    }

    let rig = Rig::new();
    rig.record(&decision(PolicyType::Sts), Ok(&TlsSession::default()));
    assert_eq!(TlsFailure::StarttlsNotSupported, rig.only_failure());
}

fn broken_handshake(failure: Option<TlsFailure>) -> ClientErrorKind {
    let source = std::io::Error::other("handshake");
    ClientErrorKind::HandshakeFailed { source, peer: encrypted(false, false, failure).peer }
}

#[test]
fn what_the_policy_lets_through_is_still_reported() {
    let rig = Rig::new();
    let expired = encrypted(true, false, Some(TlsFailure::CertificateExpired));
    rig.record(&decision(PolicyType::Sts), Ok(&expired));
    assert_eq!(TlsFailure::CertificateExpired, rig.only_failure());

    let rig = Rig::new();
    let tolerated =
        TlsDecision { tolerated_failure: Some(TlsFailure::ValidationFailure), ..decision(PolicyType::Sts) };
    rig.record(&tolerated, Ok(&encrypted(true, true, None)));
    assert_eq!(TlsFailure::ValidationFailure, rig.only_failure());
}

#[test]
fn a_host_the_policy_forbids_is_reported_with_the_reason() {
    let rig = Rig::new();
    rig.reports.record_blocked(&blocked(), None);
    let session = rig.totals().failure_details.remove(0).session;
    assert_eq!("mx.example.net", session.mx_host);
    assert_eq!(Some("MX not in policy"), session.information.as_deref());
}

#[test]
fn a_private_sending_address_is_reported_only_when_asked_and_a_configured_one_always() {
    let usual = DeliveryOptions::new("egg.test");
    let cases = [
        (usual.clone(), None),
        (DeliveryOptions { reports_non_public_sending_address: true, ..usual.clone() }, Some(LOOPBACK)),
        (DeliveryOptions { public_sending_address: Some(PUBLIC), ..usual }, Some(PUBLIC)),
    ];
    for (options, expected) in cases {
        let rig = Rig::with(options.clone());
        rig.record(&decision(PolicyType::Sts), Ok(&TlsSession::default()));
        assert_eq!(expected, rig.totals().failure_details[0].session.sending_address);

        let rig = Rig::with(options);
        rig.reports.record_blocked(&blocked(), Some(LOOPBACK));
        assert_eq!(expected, rig.totals().failure_details[0].session.sending_address);
    }
}
