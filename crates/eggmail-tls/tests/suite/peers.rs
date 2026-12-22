use std::sync::Arc;

use eggmail_testkit::{CertificateRequest, IssuedCertificate, ManualClock};
use eggmail_tls::{
    CertificateProblems, PeerReport, PeerVerifier, TlsFailure, TlsRequirements, TlsUse, TrustStore, Validation,
};
use rustls::pki_types::CertificateDer;
use time::OffsetDateTime;
use time::macros::datetime;

use crate::pki::{MX, NOW, Pki, certificate_of, expired_yesterday, self_signed, tlsa};

pub(crate) fn trusting(authorities: &[&IssuedCertificate]) -> TrustStore {
    TrustStore::trusting(authorities.iter().map(|authority| authority.encoded.as_slice()))
}

pub(crate) fn checked_but_not_enforced(host: &str) -> TlsRequirements {
    TlsRequirements {
        tls: TlsUse::Opportunistic,
        server_name: host.to_owned(),
        validation: Validation::Pkix { is_enforced: false },
    }
}

pub(crate) fn dane(records: Vec<eggmail_dns::TlsaRecord>, reference_names: &[&str]) -> TlsRequirements {
    let reference_names = reference_names.iter().map(|name| (*name).to_owned()).collect();
    TlsRequirements {
        tls: TlsUse::Required,
        server_name: MX.to_owned(),
        validation: Validation::Dane { records, reference_names },
    }
}

fn examine_at(
    now: OffsetDateTime,
    requirements: TlsRequirements,
    trust: TrustStore,
    presented: &[&IssuedCertificate],
) -> PeerReport {
    let verifier = PeerVerifier::new(requirements, trust, Arc::new(ManualClock::starting_at(now)));
    let presented: Vec<CertificateDer<'_>> =
        presented.iter().map(|certificate| CertificateDer::from(certificate.encoded.as_slice())).collect();
    let report = verifier.examine(&presented);
    assert_eq!(verifier.report().as_ref(), Some(&report));
    report
}

fn examine(requirements: TlsRequirements, trust: TrustStore, presented: &[&IssuedCertificate]) -> PeerReport {
    examine_at(NOW, requirements, trust, presented)
}

#[test]
fn a_valid_chain_for_the_host_is_verified_and_described() {
    let pki = Pki::shared();

    let report =
        examine(TlsRequirements::verified(MX), trusting(&[&pki.root]), &[&pki.leaf, &pki.intermediate]);

    assert!(report.is_accepted && report.is_verified, "{:?}", report.notes);
    assert_eq!((report.failure, report.problems.is_none()), (None, true));
    let peer = report.certificate.expect("a certificate");
    assert_eq!(peer.subject, "CN=mx.example.com");
    assert_eq!(peer.issuer, "CN=Test Intermediate");
    assert_eq!(peer.sha256, certificate_of(&pki.leaf).sha256());
}

#[test]
fn an_enforced_check_refuses_what_it_cannot_verify() {
    let pki = Pki::shared();
    let elsewhere = Pki::for_hosts(&["other.example.org"]);
    let expired = Pki::with_leaf(expired_yesterday(&[MX]));
    let stranger = CertificateRequest::for_authority("Some Other Root").self_signed();
    let own = self_signed(&[MX]);
    for (trusted, leaf, intermediate, expected) in [
        (&elsewhere.root, &elsewhere.leaf, &elsewhere.intermediate, TlsFailure::CertificateHostMismatch),
        (&expired.root, &expired.leaf, &expired.intermediate, TlsFailure::CertificateExpired),
        (&stranger, &pki.leaf, &pki.intermediate, TlsFailure::CertificateNotTrusted),
        (&stranger, &own, &pki.intermediate, TlsFailure::CertificateNotTrusted),
    ] {
        let report = examine(TlsRequirements::verified(MX), trusting(&[trusted]), &[leaf, intermediate]);

        assert_eq!((report.is_accepted, report.is_verified), (false, false));
        assert_eq!(report.failure, Some(expected));
    }
}

#[test]
fn nothing_is_trusted_without_authorities() {
    let pki = Pki::shared();

    let report = examine(TlsRequirements::verified(MX), trusting(&[]), &[&pki.leaf, &pki.intermediate, &pki.root]);

    assert_eq!((report.is_accepted, report.failure), (false, Some(TlsFailure::CertificateNotTrusted)));
}

#[test]
fn a_wildcard_certificate_is_valid_for_one_label() {
    let pki = Pki::for_hosts(&["*.example.com"]);
    let check = |host| {
        examine(TlsRequirements::verified(host), trusting(&[&pki.root]), &[&pki.leaf, &pki.intermediate])
    };

    assert!(check(MX).is_accepted);
    assert_eq!(check("a.b.example.com").failure, Some(TlsFailure::CertificateHostMismatch));
}

#[test]
fn a_check_that_is_not_enforced_tells_the_failure_and_accepts() {
    let pki = Pki::for_hosts(&["other.example.org"]);

    let report = examine(checked_but_not_enforced(MX), trusting(&[&pki.root]), &[&pki.leaf, &pki.intermediate]);

    assert_eq!((report.is_accepted, report.is_verified), (true, false));
    assert_eq!(report.failure, Some(TlsFailure::CertificateHostMismatch));
    assert!(report.notes.iter().any(|note| note.contains("tolerated")));
}

#[test]
fn a_pinned_self_signed_certificate_is_trusted_while_it_is_valid() {
    let own = self_signed(&[MX]);
    let expired = expired_yesterday(&[MX]).self_signed();

    let valid = examine(TlsRequirements::verified(MX), trusting(&[&own]), &[&own]);
    let too_late = examine(TlsRequirements::verified(MX), trusting(&[&expired]), &[&expired]);

    assert!(valid.is_verified, "{:?}", valid.notes);
    assert_eq!(too_late.failure, Some(TlsFailure::CertificateExpired));
}

#[test]
fn validity_follows_the_given_clock() {
    let pki = Pki::with_leaf(expired_yesterday(&[MX]));

    let report = examine_at(
        datetime!(2026-10-02 12:00 UTC),
        TlsRequirements::verified(MX),
        trusting(&[&pki.root]),
        &[&pki.leaf, &pki.intermediate],
    );

    assert!(report.is_verified, "{:?}", report.notes);
}

#[test]
fn a_server_without_a_certificate_is_only_accepted_when_nothing_is_checked() {
    for requirements in [TlsRequirements::verified(MX), checked_but_not_enforced(MX), dane(Vec::new(), &[MX])] {
        let report = examine(requirements, trusting(&[]), &[]);

        assert_eq!((report.is_accepted, report.failure), (false, Some(TlsFailure::ValidationFailure)));
    }

    let report = examine(TlsRequirements::opportunistic(MX), trusting(&[]), &[]);
    assert_eq!((report.is_accepted, report.is_verified), (true, false));
    assert_eq!(report.problems.to_string(), "RemoteCertificateNotAvailable");
}

#[test]
fn without_a_check_every_certificate_is_accepted_and_its_problems_are_told() {
    let own = self_signed(&["unrelated.example.net"]);
    for requirements in [TlsRequirements::opportunistic(MX), TlsRequirements::encrypted(MX)] {
        let report = examine(requirements, trusting(&[]), &[&own]);

        assert_eq!((report.is_accepted, report.is_verified, report.failure), (true, false, None));
        assert_eq!(report.problems.to_string(), "RemoteCertificateNameMismatch, RemoteCertificateChainErrors");
    }
}

#[test]
fn without_a_check_a_certificate_without_problems_counts_as_verified() {
    let pki = Pki::shared();

    let report =
        examine(TlsRequirements::opportunistic(MX), trusting(&[&pki.root]), &[&pki.leaf, &pki.intermediate]);

    assert!(report.is_verified);
    assert_eq!(report.problems, CertificateProblems::default());
    assert_eq!(report.problems.to_string(), "None");
}

#[test]
fn dane_replaces_the_public_authorities() {
    let own = self_signed(&["whatever.example.net"]);
    let pki = Pki::shared();

    let pinned = examine(dane(vec![tlsa(&own, 3, 1, 1)], &[MX]), trusting(&[]), &[&own]);
    let mismatched = examine(
        dane(vec![tlsa(&own, 3, 1, 1)], &[MX]),
        trusting(&[&pki.root]),
        &[&pki.leaf, &pki.intermediate],
    );

    assert!(pinned.is_accepted && pinned.is_verified);
    assert_eq!((mismatched.is_accepted, mismatched.failure), (false, Some(TlsFailure::ValidationFailure)));
}

#[test]
fn dane_uses_the_presented_chain_and_the_reference_names() {
    let pki = Pki::for_hosts(&["real.example.org"]);
    let requirements = dane(vec![tlsa(&pki.root, 2, 1, 1)], &["real.example.org", MX]);

    let report = examine(requirements, trusting(&[]), &[&pki.leaf, &pki.intermediate, &pki.root]);

    assert!(report.is_accepted, "{:?}", report.notes);
}

#[test]
fn dane_without_records_is_an_invalid_policy() {
    let pki = Pki::shared();

    let report = examine(dane(Vec::new(), &[MX]), trusting(&[&pki.root]), &[&pki.leaf, &pki.intermediate]);

    assert_eq!((report.is_accepted, report.failure), (false, Some(TlsFailure::TlsaInvalid)));
}

#[test]
fn an_unreadable_certificate_is_refused_when_the_check_is_enforced() {
    let unreadable = [CertificateDer::from([0x30, 0x03, 0x02, 0x01, 0x01].as_slice())];
    for (requirements, is_accepted) in [
        (TlsRequirements::verified(MX), false),
        (dane(Vec::new(), &[MX]), false),
        (checked_but_not_enforced(MX), true),
        (TlsRequirements::opportunistic(MX), true),
    ] {
        let clock = Arc::new(ManualClock::starting_at(NOW));
        let report = PeerVerifier::new(requirements, trusting(&[]), clock).examine(&unreadable);

        assert_eq!((report.is_accepted, report.is_verified), (is_accepted, false));
    }
}
