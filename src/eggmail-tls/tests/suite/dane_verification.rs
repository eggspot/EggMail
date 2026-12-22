use eggmail_dns::TlsaRecord;
use eggmail_testkit::CertificateRequest;
use eggmail_tls::dane::{DaneVerification, presentation, verify, why_unusable};
use eggmail_tls::{Certificate, TlsFailure};
use time::macros::datetime;

use crate::pki::{MX, NOW, Pki, certificate_of, expired_yesterday, parsed, self_signed, tlsa};

const EVERY_SELECTION: [(u8, u8); 6] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)];

fn check(records: &[TlsaRecord], chain: &[Certificate]) -> DaneVerification {
    check_for(records, chain, &[MX])
}

fn check_for(records: &[TlsaRecord], chain: &[Certificate], names: &[&str]) -> DaneVerification {
    let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    verify(records, &chain[0], &chain[1..], &names, NOW)
}

fn has_note(verification: &DaneVerification, text: &str) -> bool {
    verification.notes.iter().any(|note| note.contains(text))
}

#[test]
fn an_end_entity_record_matches_its_leaf_for_every_selector_and_matching_type() {
    let pki = Pki::shared();
    for (selector, matching_type) in EVERY_SELECTION {
        let found = check(&[tlsa(&pki.leaf, 3, selector, matching_type)], &pki.full_chain()).result.expect("a match");

        assert_eq!((found.usage, found.selector, found.matching_type), (3, selector, matching_type));
        assert_eq!(found.certificate_subject, "CN=mx.example.com");
    }
}

#[test]
fn an_end_entity_record_does_not_match_another_certificate() {
    for (selector, matching_type) in EVERY_SELECTION {
        let records = [tlsa(&Pki::other().leaf, 3, selector, matching_type)];

        assert_eq!(check(&records, &Pki::shared().full_chain()).result, Err(TlsFailure::ValidationFailure));
    }
}

#[test]
fn an_end_entity_record_ignores_the_host_name_the_validity_and_the_issuer() {
    let expired = Pki::with_leaf(expired_yesterday(&["something-else.example.net"]));
    let untrusted = self_signed(&["whatever.example.org"]);

    assert!(check(&[tlsa(&expired.leaf, 3, 1, 1)], &expired.full_chain()).result.is_ok());
    assert!(check(&[tlsa(&untrusted, 3, 1, 1)], &parsed(&[&untrusted])).result.is_ok());
}

#[test]
fn one_matching_record_of_several_is_enough() {
    let pki = Pki::shared();
    let records = [tlsa(&Pki::other().leaf, 3, 1, 1), tlsa(&pki.leaf, 3, 0, 2)];

    assert_eq!(check(&records, &pki.full_chain()).result.expect("a match").matching_type, 2);
}

#[test]
fn an_unreadable_public_key_is_skipped_and_the_next_record_still_anchors() {
    let pki = Pki::shared();
    let mut damaged = tlsa(&pki.intermediate, 2, 1, 0);
    let curve = [0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
    let at = damaged.data.windows(curve.len()).position(|bytes| bytes == curve).expect("a P-256 key");
    damaged.data[at + 3] ^= 0xC5;

    let found = check(&[damaged, tlsa(&pki.intermediate, 2, 1, 1)], &pki.full_chain());

    assert_eq!(found.result.expect("a match").matching_type, 1);
}

#[test]
fn an_authority_record_anchors_at_the_presented_root_or_intermediate() {
    let pki = Pki::shared();
    for (selector, matching_type) in EVERY_SELECTION {
        let at_root = check(&[tlsa(&pki.root, 2, selector, matching_type)], &pki.full_chain());
        let at_intermediate = check(&[tlsa(&pki.intermediate, 2, selector, matching_type)], &pki.chain_without_root());

        assert_eq!(at_root.result.expect("a match at the root").usage, 2);
        assert!(at_intermediate.result.is_ok(), "{:?}", at_intermediate.notes);
    }
}

#[test]
fn an_authority_published_in_full_does_not_have_to_be_presented() {
    let pki = Pki::shared();
    for selector in [0, 1] {
        let found = check(&[tlsa(&pki.root, 2, selector, 0)], &pki.chain_without_root());

        assert!(found.result.is_ok(), "{:?}", found.notes);
    }
}

#[test]
fn a_hash_of_an_authority_that_is_not_presented_cannot_anchor() {
    let pki = Pki::shared();
    for (selector, matching_type) in [(0, 1), (1, 1), (0, 2), (1, 2)] {
        let found = check(&[tlsa(&pki.root, 2, selector, matching_type)], &pki.chain_without_root());

        assert_eq!(found.result, Err(TlsFailure::ValidationFailure));
    }
}

#[test]
fn chains_with_rsa_keys_anchor() {
    let root = CertificateRequest::for_authority("RSA Root").with_rsa_key().self_signed();
    let rsa_leaf = CertificateRequest::for_hosts(&[MX]).with_rsa_key().signed_by(&root);
    let ecdsa_leaf = CertificateRequest::for_hosts(&[MX]).signed_by(&root);
    for leaf in [rsa_leaf, ecdsa_leaf] {
        let found = check(&[tlsa(&root, 2, 1, 1)], &parsed(&[&leaf, &root]));

        assert!(found.result.is_ok(), "{:?}", found.notes);
    }
}

#[test]
fn the_leaf_can_be_its_own_authority() {
    let leaf = self_signed(&[MX]);

    assert!(check(&[tlsa(&leaf, 2, 1, 1)], &parsed(&[&leaf])).result.is_ok());
}

#[test]
fn an_authority_record_needs_a_certificate_for_one_of_the_names() {
    let elsewhere = Pki::for_hosts(&["real.example.org"]);
    let records = [tlsa(&elsewhere.root, 2, 1, 1)];
    let wildcard = Pki::for_hosts(&["*.example.com"]);
    let wildcard_records = [tlsa(&wildcard.root, 2, 1, 1)];
    let mismatch = Err(TlsFailure::CertificateHostMismatch);

    assert_eq!(check(&records, &elsewhere.full_chain()).result, mismatch);
    assert!(check_for(&records, &elsewhere.full_chain(), &["real.example.org", MX]).result.is_ok());
    assert!(check(&wildcard_records, &wildcard.full_chain()).result.is_ok());
    assert_eq!(check_for(&wildcard_records, &wildcard.full_chain(), &["a.b.example.com"]).result, mismatch);
}

#[test]
fn an_authority_record_does_not_use_the_common_name() {
    let pki = Pki::with_leaf(CertificateRequest::for_hosts(&[]).named(MX));

    let found = check(&[tlsa(&pki.root, 2, 1, 1)], &pki.full_chain());

    assert_eq!(found.result, Err(TlsFailure::CertificateHostMismatch));
}

#[test]
fn an_authority_record_needs_a_certificate_that_is_valid_now() {
    let expired = Pki::with_leaf(expired_yesterday(&[MX]));
    let future = CertificateRequest::for_hosts(&[MX])
        .valid(datetime!(2026-10-13 12:00 UTC), datetime!(2026-12-01 0:00 UTC));
    let not_yet_valid = Pki::with_leaf(future);
    for pki in [&expired, &not_yet_valid] {
        let found = check(&[tlsa(&pki.root, 2, 1, 1)], &pki.full_chain());

        assert_eq!(found.result, Err(TlsFailure::CertificateExpired));
    }

    let chain = expired.full_chain();
    let while_valid = datetime!(2026-10-02 12:00 UTC);
    let earlier = verify(&[tlsa(&expired.root, 2, 1, 1)], &chain[0], &chain[1..], &[MX.to_owned()], while_valid);
    assert!(earlier.result.is_ok());
}

#[test]
fn a_leaf_of_another_authority_does_not_anchor() {
    let pki = Pki::shared();
    let rogue_root = CertificateRequest::for_authority("Rogue Root").self_signed();
    let rogue_leaf = CertificateRequest::for_hosts(&[MX]).signed_by(&rogue_root);

    let found = check(&[tlsa(&pki.root, 2, 1, 1)], &parsed(&[&rogue_leaf, &rogue_root, &pki.root]));

    assert_eq!(found.result, Err(TlsFailure::ValidationFailure));
}

#[test]
fn an_issuer_with_the_right_name_and_another_key_does_not_anchor() {
    let pki = Pki::shared();
    let namesake = CertificateRequest::for_authority("Test Intermediate").signed_by(&pki.root);

    let found = check(&[tlsa(&pki.root, 2, 1, 1)], &parsed(&[&pki.leaf, &namesake, &pki.root]));

    assert_eq!(found.result, Err(TlsFailure::ValidationFailure));
}

#[test]
fn an_issuer_without_authority_does_not_anchor() {
    let root = CertificateRequest::for_authority("Test Root").self_signed();
    let not_an_authority = CertificateRequest::for_authority("Not A CA").without_authority().signed_by(&root);
    let leaf = CertificateRequest::for_hosts(&[MX]).signed_by(&not_an_authority);

    let found = check(&[tlsa(&root, 2, 1, 1)], &parsed(&[&leaf, &not_an_authority, &root]));

    assert_eq!(found.result, Err(TlsFailure::ValidationFailure));
}

#[test]
fn a_hostile_chain_with_many_certificates_is_cut_off() {
    let pki = Pki::shared();
    let mut chain = parsed(&[&pki.leaf]);
    for _ in 0..60 {
        let namesake = CertificateRequest::for_authority("Test Intermediate").signed_by(&pki.root);
        chain.push(certificate_of(&namesake));
    }

    chain.extend(parsed(&[&pki.intermediate, &pki.root]));

    assert_eq!(check(&[tlsa(&pki.root, 2, 1, 1)], &chain).result, Err(TlsFailure::ValidationFailure));
}

#[test]
fn an_end_entity_match_wins_over_a_failing_authority_record() {
    let pki = Pki::for_hosts(&["other.example.org"]);

    let found = check(&[tlsa(&pki.root, 2, 1, 1), tlsa(&pki.leaf, 3, 1, 1)], &pki.full_chain());

    assert_eq!(found.result.expect("a match").usage, 3);
}

#[test]
fn records_that_need_the_public_authorities_are_ignored() {
    let pki = Pki::shared();
    for usage in [0, 1] {
        let alone = check(&[tlsa(&pki.leaf, usage, 1, 1)], &pki.full_chain());
        let with_usable = check(&[tlsa(&pki.leaf, usage, 1, 1), tlsa(&pki.leaf, 3, 1, 1)], &pki.full_chain());

        assert_eq!(alone.result, Err(TlsFailure::TlsaInvalid));
        assert!(has_note(&alone, "not used for SMTP"));
        assert!(with_usable.result.is_ok());
        assert!(has_note(&with_usable, "not used for SMTP"));
    }
}

#[test]
fn malformed_records_are_unusable() {
    let pki = Pki::shared();
    for (usage, selector, matching_type, length) in
        [(4, 1, 1, 32), (3, 2, 1, 32), (3, 1, 3, 32), (3, 1, 1, 31), (3, 1, 2, 32), (3, 1, 0, 0)]
    {
        let record = TlsaRecord { usage, selector, matching_type, data: vec![0; length] };

        assert!(why_unusable(&record).is_some(), "{record:?}");
        assert_eq!(check(&[record], &pki.full_chain()).result, Err(TlsFailure::TlsaInvalid));
    }

    assert_eq!(check(&[], &pki.full_chain()).result, Err(TlsFailure::TlsaInvalid));
}

#[test]
fn an_authority_record_for_an_unrelated_chain_is_a_validation_failure() {
    let found = check(&[tlsa(&Pki::other().root, 2, 1, 1)], &Pki::shared().full_chain());

    assert_eq!(found.result, Err(TlsFailure::ValidationFailure));
    assert!(has_note(&found, "no TLSA record matched"));
}

#[test]
fn a_record_is_presented_the_way_reports_need_it() {
    let record = TlsaRecord { usage: 3, selector: 1, matching_type: 1, data: vec![0xAB; 32] };

    let text = presentation("_25._tcp.mx.example.com", &record);

    assert_eq!(text, format!("_25._tcp.mx.example.com. IN TLSA ( 3 1 1 {} )", "ab".repeat(32)));
}
