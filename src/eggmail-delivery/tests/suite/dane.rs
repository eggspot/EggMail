use aws_lc_rs::digest::{SHA256, SHA512, digest};
use eggmail_dns::RecordType;
use eggmail_dns::names::tlsa_name;
use eggmail_testkit::{CertificateRequest, FakeMailHost, HostBehaviour, IssuedCertificate, StartTlsConduct};
use eggmail_tls::reporting::PolicyTotals;
use eggmail_tls::{Certificate, PolicyType, TlsFailure, TlsPreferences};

use crate::lab::{Lab, LabOptions};
use crate::rig::{MX_HOST, RECIPIENT};

const PUBLIC_KEY_DIGEST: [u8; 3] = [3, 1, 1];

struct Signed {
    lab: Lab,
    host: FakeMailHost,
    certificate: IssuedCertificate,
}

impl Signed {
    async fn start(options: LabOptions) -> Self {
        let (lab, host) = Lab::with_host(options, HostBehaviour::default()).await;
        let certificate = lab.certificate_for(MX_HOST);
        host.change(|behaviour| behaviour.certificates = Some(certificate.for_server()));
        Self { lab, host, certificate }
    }

    fn record_name(&self) -> String {
        tlsa_name(MX_HOST, self.host.port()).expect("a host name")
    }

    fn publish(&self, parameters: [u8; 3], certificate: &IssuedCertificate) {
        self.lab.rig.dns.tlsa(MX_HOST, self.host.port(), parameters, &association(certificate, parameters));
    }

    fn sign_everything(&self) {
        self.lab.rig.dns.authenticate(&["dest.example", MX_HOST, &self.record_name()]);
    }
}

fn association(certificate: &IssuedCertificate, [_, selector, matching_type]: [u8; 3]) -> Vec<u8> {
    let certificate = Certificate::parse(&certificate.encoded).expect("a certificate");
    let selected = if selector == 0 { certificate.encoded() } else { certificate.public_key_info() };
    match matching_type {
        1 => digest(&SHA256, selected).as_ref().to_vec(),
        2 => digest(&SHA512, selected).as_ref().to_vec(),
        _ => selected.to_vec(),
    }
}

fn unrelated() -> IssuedCertificate {
    CertificateRequest::for_hosts(&["some.other.example"]).self_signed()
}

fn failures(policy: &PolicyTotals) -> Vec<TlsFailure> {
    policy.failure_details.iter().map(|detail| detail.session.failure).collect()
}

#[tokio::test]
async fn a_signed_record_that_matches_the_certificate_authenticates_the_host() {
    for (selector, matching_type) in [(1, 1), (1, 2), (0, 1), (0, 0)] {
        let signed = Signed::start(LabOptions::default()).await;
        signed.publish([3, selector, matching_type], &signed.certificate);
        signed.sign_everything();
        let tls = signed.lab.deliver_over_tls(RECIPIENT).await;
        assert!(signed.host.only_message().is_encrypted && tls.verified, "{selector} {matching_type}");
        assert_eq!(tls.policy_applied.as_deref(), Some("Dane"));

        let reported = signed.lab.reported_policy();
        assert_eq!((reported.successes, reported.failures), (1, 0));
        assert_eq!((reported.policy.policy_type, reported.policy.lines.len()), (PolicyType::Tlsa, 1));
    }
}

#[tokio::test]
async fn a_signed_record_vouches_for_a_certificate_no_authority_knows_and_no_name_fits() {
    let signed = Signed::start(LabOptions::default()).await;
    let certificate = CertificateRequest::for_hosts(&["whatever.invalid"]).self_signed();
    signed.host.change(|behaviour| behaviour.certificates = Some(certificate.for_server()));
    signed.publish(PUBLIC_KEY_DIGEST, &certificate);
    signed.sign_everything();
    assert!(signed.lab.deliver_over_tls(RECIPIENT).await.verified);
}

#[tokio::test]
async fn one_of_two_published_records_is_enough_while_a_certificate_is_being_replaced() {
    let signed = Signed::start(LabOptions::default()).await;
    signed.publish(PUBLIC_KEY_DIGEST, &unrelated());
    signed.publish(PUBLIC_KEY_DIGEST, &signed.certificate);
    signed.sign_everything();
    assert!(signed.lab.deliver_over_tls(RECIPIENT).await.verified);
}

#[tokio::test]
async fn a_signed_record_for_another_certificate_delays_the_mail_until_the_record_is_corrected() {
    let signed = Signed::start(LabOptions::default()).await;
    signed.publish(PUBLIC_KEY_DIGEST, &unrelated());
    signed.sign_everything();
    let (message_id, deferred) = signed.lab.defer(RECIPIENT).await;
    assert!(signed.host.messages().is_empty());
    assert_eq!(deferred.enhanced_code.as_deref(), Some("4.7.5"));
    let reported = signed.lab.reported_policy();
    assert_eq!((reported.successes, failures(&reported)), (0, vec![TlsFailure::ValidationFailure]));

    signed.lab.rig.dns.remove(&signed.record_name());
    signed.publish(PUBLIC_KEY_DIGEST, &signed.certificate);
    signed.lab.retry_and_deliver(message_id).await;
    assert!(signed.host.only_message().is_encrypted);
}

#[tokio::test]
async fn a_record_counts_only_when_both_it_and_the_list_of_mail_hosts_are_signed() {
    for is_record_signed in [true, false] {
        let signed = Signed::start(LabOptions::default()).await;
        signed.publish(PUBLIC_KEY_DIGEST, &unrelated());
        let record_name = signed.record_name();
        let other = if is_record_signed { record_name.as_str() } else { "dest.example" };
        signed.lab.rig.dns.authenticate(&[MX_HOST, other]);
        let tls = signed.lab.deliver_over_tls(RECIPIENT).await;
        assert_eq!(tls.policy_applied.as_deref(), Some("Opportunistic"), "{is_record_signed}");
        assert!(signed.lab.reported_policies().is_empty(), "{is_record_signed}");
    }
}

#[tokio::test]
async fn signed_records_that_mail_cannot_use_keep_the_mail_from_the_host() {
    for parameters in [[0, 1, 1], [1, 1, 0]] {
        let signed = Signed::start(LabOptions::default()).await;
        signed.publish(parameters, &signed.certificate);
        signed.sign_everything();
        signed.lab.defer(RECIPIENT).await;
        assert_eq!(signed.host.connection_count(), 0, "{parameters:?}");
        assert_eq!(failures(&signed.lab.reported_policy()), [TlsFailure::TlsaInvalid], "{parameters:?}");
    }
}

#[tokio::test]
async fn a_record_that_cannot_be_looked_up_keeps_the_mail_from_the_host_until_it_can() {
    let signed = Signed::start(LabOptions::default()).await;
    signed.publish(PUBLIC_KEY_DIGEST, &signed.certificate);
    signed.sign_everything();
    signed.lab.rig.dns.fail(&signed.record_name(), RecordType::TLSA);
    let (message_id, _) = signed.lab.defer(RECIPIENT).await;
    assert_eq!(signed.host.connection_count(), 0);
    assert_eq!(failures(&signed.lab.reported_policy()), [TlsFailure::DnssecInvalid]);
    signed.lab.rig.dns.repair(&signed.record_name(), RecordType::TLSA);
    signed.lab.retry_and_deliver(message_id).await;
    assert_eq!(signed.host.messages().len(), 1);

    let signed = Signed::start(LabOptions::default()).await;
    signed.publish(PUBLIC_KEY_DIGEST, &signed.certificate);
    signed.sign_everything();
    signed.lab.rig.dns.leave_unanswered(&signed.record_name(), RecordType::TLSA);
    signed.lab.defer(RECIPIENT).await;
    assert_eq!(signed.host.connection_count(), 0);
}

#[tokio::test]
async fn a_failing_name_server_of_an_unsigned_host_does_not_delay_the_mail() {
    let signed = Signed::start(LabOptions::default()).await;
    signed.lab.rig.dns.authenticate(&["dest.example"]).fail(&signed.record_name(), RecordType::TLSA);
    let tls = signed.lab.deliver_over_tls(RECIPIENT).await;
    assert_eq!(tls.policy_applied.as_deref(), Some("Opportunistic"));
}

#[tokio::test]
async fn a_certificate_of_the_published_authority_may_name_the_recipient_domain_only() {
    for (name, is_accepted) in [("dest.example", true), ("other.example", false)] {
        let signed = Signed::start(LabOptions::default()).await;
        let certificate = signed.lab.certificate_for(name);
        signed.host.change(|behaviour| behaviour.certificates = Some(certificate.for_server()));
        signed.publish([2, 0, 0], &signed.lab.authority);
        signed.sign_everything();
        if is_accepted {
            assert!(signed.lab.deliver_over_tls(RECIPIENT).await.verified, "{name}");
        } else {
            signed.lab.defer(RECIPIENT).await;
            assert_eq!(failures(&signed.lab.reported_policy()), [TlsFailure::CertificateHostMismatch], "{name}");
        }
    }
}

#[tokio::test]
async fn a_host_without_records_gets_no_mail_when_they_are_required() {
    let preferences = TlsPreferences { requires_dane: true, ..TlsPreferences::default() };
    let signed = Signed::start(LabOptions { preferences, ..LabOptions::default() }).await;
    signed.sign_everything();
    signed.lab.defer(RECIPIENT).await;
    assert_eq!(signed.host.connection_count(), 0);
    assert_eq!(failures(&signed.lab.reported_policy()), [TlsFailure::DaneRequired]);
}

#[tokio::test]
async fn a_host_with_signed_records_never_gets_mail_in_plaintext() {
    let signed = Signed::start(LabOptions::default()).await;
    signed.publish(PUBLIC_KEY_DIGEST, &signed.certificate);
    signed.sign_everything();
    signed.lab.deliver("one@dest.example").await;
    signed.host.change(|behaviour| behaviour.certificates = None);
    signed.host.drop_connections();
    signed.lab.defer("two@dest.example").await;
    assert!(signed.host.only_message().is_encrypted);
    assert_eq!(failures(&signed.lab.reported_policy()), [TlsFailure::StarttlsNotSupported]);

    let signed = Signed::start(LabOptions::default()).await;
    signed.publish(PUBLIC_KEY_DIGEST, &signed.certificate);
    signed.sign_everything();
    signed.host.change(|behaviour| behaviour.start_tls = StartTlsConduct::ClosesAfterItsReply);
    signed.lab.defer(RECIPIENT).await;
    assert_eq!((signed.host.messages().len(), signed.host.connection_count()), (0, 1));
}

#[tokio::test]
async fn signed_records_win_over_an_mta_sts_policy_that_would_refuse_the_host() {
    let signed = Signed::start(LabOptions::default()).await;
    signed.publish(PUBLIC_KEY_DIGEST, &signed.certificate);
    signed.sign_everything();
    signed.lab.publish_mta_sts("v1", "enforce", &["mx.unrelated.example"]);
    let tls = signed.lab.deliver_over_tls(RECIPIENT).await;
    assert_eq!(tls.policy_applied.as_deref(), Some("Dane"));
}

#[tokio::test]
async fn a_mail_host_that_is_an_alias_is_authenticated_by_the_records_of_its_target() {
    const TARGET: &str = "real.provider.example";
    let lab = Lab::start(LabOptions::default()).await;
    let certificate = lab.certificate_for(TARGET);
    let host = lab.add_host(TARGET, HostBehaviour::with_certificates(certificate.for_server())).await;
    lab.ports.set(MX_HOST, host.port());
    let record_name = tlsa_name(TARGET, host.port()).expect("a host name");
    let data = association(&certificate, PUBLIC_KEY_DIGEST);
    let dns = &lab.rig.dns;
    dns.remove(MX_HOST).cname(MX_HOST, TARGET).tlsa(TARGET, host.port(), PUBLIC_KEY_DIGEST, &data);
    dns.authenticate(&["dest.example", MX_HOST, TARGET, &record_name]);
    let tls = lab.deliver_over_tls(RECIPIENT).await;
    assert!(tls.verified);
    assert_eq!(tls.policy_applied.as_deref(), Some("Dane"));
}
