use std::collections::HashSet;
use std::sync::Arc;

use eggmail_dns::TlsaRecord;
use eggmail_tls::dane::TlsaRecords;
use eggmail_tls::mta_sts::MtaStsSource;
use eggmail_tls::policy::decide;
use eggmail_tls::{
    DaneLookup, MtaStsLookup, MtaStsPolicy, PolicyType, TlsDecision, TlsFailure, TlsLevel, TlsPolicyKind,
    TlsPreferences, TlsRequirements, TlsUse, Validation,
};

const DOMAIN: &str = "example.com";
const MX: &str = "mail.example.com";
const TLSA_NAME: &str = "_25._tcp.mail.example.com";
const LEVELS: [TlsLevel; 4] = [TlsLevel::None, TlsLevel::May, TlsLevel::Encrypt, TlsLevel::Verify];

pub(crate) fn mta_sts(mode: &str, mx: &[&str]) -> MtaStsLookup {
    let mx: String = mx.iter().map(|pattern| format!("mx: {pattern}\n")).collect();
    let text = format!("version: STSv1\nmode: {mode}\n{mx}max_age: 86400\n");
    MtaStsLookup {
        source: MtaStsSource::Fetched,
        policy: Some(Arc::new(MtaStsPolicy::parse(text.as_bytes()).expect("a policy"))),
        policy_id: Some("id1".to_owned()),
        failure: None,
        detail: None,
    }
}

fn failed_mta_sts(failure: TlsFailure) -> MtaStsLookup {
    MtaStsLookup { failure: Some(failure), detail: Some("HTTP 500".to_owned()), ..MtaStsLookup::without_policy() }
}

fn no_dane() -> DaneLookup {
    DaneLookup::NotApplicable("no TLSA records".to_owned())
}

fn record(first_byte: u8) -> TlsaRecord {
    let mut data = vec![0; 32];
    data[0] = first_byte;
    TlsaRecord { usage: 3, selector: 1, matching_type: 1, data }
}

fn records(usable: Vec<TlsaRecord>, ignored: Vec<TlsaRecord>) -> TlsaRecords {
    TlsaRecords { name: TLSA_NAME.to_owned(), usable, ignored, reference_names: vec![MX.to_owned()] }
}

fn usable_dane() -> DaneLookup {
    DaneLookup::Usable(records(vec![record(0)], Vec::new()))
}

fn unusable_dane() -> DaneLookup {
    DaneLookup::Unusable(records(Vec::new(), vec![TlsaRecord { usage: 1, ..record(0) }]))
}

fn failed_dane() -> DaneLookup {
    DaneLookup::Failed { failure: TlsFailure::DnssecInvalid, detail: "SERVFAIL".to_owned() }
}

fn at_level(level: TlsLevel) -> TlsPreferences {
    TlsPreferences { level, ..TlsPreferences::default() }
}

fn decision(level: TlsLevel, mta_sts: &MtaStsLookup, dane: DaneLookup) -> TlsDecision {
    decide(DOMAIN, MX, &at_level(level), mta_sts, dane)
}

fn by_level(level: TlsLevel) -> TlsDecision {
    decision(level, &MtaStsLookup::without_policy(), no_dane())
}

fn is_enforced(requirements: &TlsRequirements) -> bool {
    matches!(requirements.validation, Validation::Pkix { is_enforced: true } | Validation::Dane { .. })
}

#[test]
fn every_different_requirement_needs_its_own_connection() {
    let may = TlsLevel::May;
    let without = MtaStsLookup::without_policy();
    let with_record = |first| DaneLookup::Usable(records(vec![record(first)], Vec::new()));
    let decisions = [
        by_level(TlsLevel::None),
        by_level(may),
        by_level(TlsLevel::Encrypt),
        by_level(TlsLevel::Verify),
        decision(may, &mta_sts("testing", &[MX]), no_dane()),
        decision(may, &without, with_record(1)),
        decision(may, &without, with_record(2)),
        decide(DOMAIN, "mx2.example.com", &at_level(TlsLevel::Verify), &without, no_dane()),
    ];

    let distinct: HashSet<&TlsRequirements> = decisions.iter().map(|decision| &decision.requirements).collect();

    assert_eq!(distinct.len(), decisions.len());
    assert!(distinct.contains(&by_level(may).requirements));
    assert!(distinct.contains(&decision(may, &without, with_record(1)).requirements));
}

#[test]
fn the_default_encrypts_when_it_can_and_checks_nothing() {
    let decided = decide(
        DOMAIN,
        "MAIL.example.com.",
        &TlsPreferences::default(),
        &MtaStsLookup::without_policy(),
        no_dane(),
    );

    assert_eq!(decided.kind, TlsPolicyKind::Opportunistic);
    assert_eq!(decided.kind.to_string(), "Opportunistic");
    assert_eq!(decided.requirements, TlsRequirements::opportunistic(MX));
    assert_eq!(decided.mx_host, MX);
    assert_eq!(decided.reported_policy.policy_type, PolicyType::NoPolicyFound);
    assert!(decided.reported_policy.lines.is_empty());
    assert!(decided.allows_plaintext() && decided.blocked.is_none());
}

#[test]
fn the_level_none_turns_everything_off() {
    let decided = decision(TlsLevel::None, &mta_sts("enforce", &["other.example.org"]), failed_dane());

    assert_eq!((decided.kind, decided.requirements.tls), (TlsPolicyKind::Disabled, TlsUse::Disabled));
    assert_eq!(decided.reported_policy.policy_type, PolicyType::NoPolicyFound);
    assert!(decided.allows_plaintext() && decided.blocked.is_none());
}

#[test]
fn encrypt_and_verify_never_allow_plaintext() {
    let encrypt = by_level(TlsLevel::Encrypt);
    let verify = by_level(TlsLevel::Verify);

    assert_eq!((encrypt.kind, encrypt.requirements), (TlsPolicyKind::Encrypt, TlsRequirements::encrypted(MX)));
    assert_eq!((verify.kind, verify.requirements), (TlsPolicyKind::Verify, TlsRequirements::verified(MX)));
    assert!(!by_level(TlsLevel::Encrypt).allows_plaintext());
    assert!(!by_level(TlsLevel::Verify).allows_plaintext());
}

#[test]
fn an_enforced_policy_requires_a_verified_connection_to_a_listed_host() {
    let listed = decision(TlsLevel::May, &mta_sts("enforce", &["*.example.com"]), no_dane());
    let unlisted = decision(TlsLevel::May, &mta_sts("enforce", &["other.example.org"]), no_dane());

    assert_eq!((listed.kind, &listed.requirements), (TlsPolicyKind::MtaStsEnforce, &TlsRequirements::verified(MX)));
    assert_eq!(listed.reported_policy.policy_type, PolicyType::Sts);
    assert_eq!(listed.reported_policy.mx_hosts, ["*.example.com"]);
    assert!(listed.blocked.is_none() && !listed.allows_plaintext());

    let blocked = unlisted.blocked.as_ref().expect("a blocked host");
    assert_eq!(blocked.failure, TlsFailure::ValidationFailure);
    assert!(blocked.reason.contains("not listed"));
    assert!(!unlisted.allows_plaintext());
    assert!(unlisted.reasons.iter().any(|reason| reason.failure == Some(TlsFailure::ValidationFailure)));
}

#[test]
fn a_policy_in_testing_checks_and_delivers_anyway() {
    let listed = decision(TlsLevel::May, &mta_sts("testing", &[MX]), no_dane());
    let unlisted = decision(TlsLevel::May, &mta_sts("testing", &["other.example.org"]), no_dane());

    assert_eq!(listed.kind, TlsPolicyKind::MtaStsTesting);
    assert_eq!(listed.requirements.validation, Validation::Pkix { is_enforced: false });
    assert_eq!((listed.requirements.tls, listed.tolerated_failure), (TlsUse::Opportunistic, None));
    assert!(listed.allows_plaintext());
    assert!(unlisted.blocked.is_none());
    assert_eq!(unlisted.tolerated_failure, Some(TlsFailure::ValidationFailure));
    assert!(unlisted.reasons.iter().any(|reason| reason.message.contains("testing")));
}

#[test]
fn a_policy_in_testing_never_lowers_a_stricter_level() {
    let encrypt = decision(TlsLevel::Encrypt, &mta_sts("testing", &[MX]), no_dane());
    let verify = decision(TlsLevel::Verify, &mta_sts("testing", &[MX]), no_dane());

    assert_eq!((encrypt.requirements.tls, is_enforced(&encrypt.requirements)), (TlsUse::Required, false));
    assert_eq!(verify.requirements, TlsRequirements::verified(MX));
}

#[test]
fn a_policy_with_mode_none_is_no_policy() {
    let decided = decision(TlsLevel::May, &mta_sts("none", &[]), no_dane());

    assert_eq!(decided.kind, TlsPolicyKind::Opportunistic);
    assert_eq!(decided.reported_policy.policy_type, PolicyType::NoPolicyFound);
}

#[test]
fn trouble_with_the_policy_is_explained_even_when_nothing_is_enforced() {
    let without_policy =
        decision(TlsLevel::May, &failed_mta_sts(TlsFailure::StsPolicyFetchError), no_dane());
    let cached =
        MtaStsLookup { failure: Some(TlsFailure::StsWebpkiInvalid), ..mta_sts("enforce", &[MX]) };
    let with_cached_policy = decision(TlsLevel::May, &cached, no_dane());

    assert_eq!(without_policy.kind, TlsPolicyKind::Opportunistic);
    assert_eq!(without_policy.reasons.len(), 1);
    assert_eq!(without_policy.reasons[0].policy_type, PolicyType::Sts);
    assert_eq!(without_policy.reasons[0].failure, Some(TlsFailure::StsPolicyFetchError));
    assert_eq!(with_cached_policy.kind, TlsPolicyKind::MtaStsEnforce);
    assert_eq!(with_cached_policy.reasons[0].failure, Some(TlsFailure::StsWebpkiInvalid));
}

#[test]
fn dane_wins_over_every_state_of_mta_sts() {
    for mta_sts in [
        MtaStsLookup::without_policy(),
        mta_sts("testing", &[MX]),
        mta_sts("enforce", &[MX]),
        mta_sts("enforce", &["other.example.org"]),
    ] {
        let decided = decision(TlsLevel::May, &mta_sts, usable_dane());

        assert_eq!(decided.kind, TlsPolicyKind::Dane);
        assert_eq!(decided.requirements.tls, TlsUse::Required);
        assert_eq!(
            decided.requirements.validation,
            Validation::Dane { records: vec![record(0)], reference_names: vec![MX.to_owned()] }
        );
        assert_eq!(decided.reported_policy.policy_type, PolicyType::Tlsa);
        assert!(decided.reported_policy.lines[0].starts_with("_25._tcp.mail.example.com. IN TLSA ( 3 1 1 0000"));
        assert!(decided.blocked.is_none() && !decided.allows_plaintext());
    }
}

#[test]
fn failing_dane_blocks_the_host_whatever_mta_sts_allows() {
    for mta_sts in [mta_sts("testing", &[MX]), mta_sts("testing", &["other.example.org"])] {
        for (dane, expected) in
            [(unusable_dane(), TlsFailure::TlsaInvalid), (failed_dane(), TlsFailure::DnssecInvalid)]
        {
            let decided = decision(TlsLevel::May, &mta_sts, dane);

            assert_eq!(decided.blocked.as_ref().map(|blocked| blocked.failure), Some(expected));
            assert_eq!(decided.reported_policy.policy_type, PolicyType::Tlsa);
            assert_eq!(decided.reasons[0].failure, Some(expected));
            assert!(!decided.allows_plaintext());
        }
    }
}

#[test]
fn required_dane_blocks_hosts_without_it() {
    let preferences = TlsPreferences { requires_dane: true, ..TlsPreferences::default() };

    let without = decide(DOMAIN, MX, &preferences, &mta_sts("enforce", &[MX]), no_dane());
    let with = decide(DOMAIN, MX, &preferences, &MtaStsLookup::without_policy(), usable_dane());

    assert_eq!(without.blocked.map(|blocked| blocked.failure), Some(TlsFailure::DaneRequired));
    assert_eq!((with.kind, with.blocked), (TlsPolicyKind::Dane, None));
}

#[test]
fn no_combination_weakens_the_configured_level() {
    let mta_sts_states = [
        MtaStsLookup::without_policy(),
        mta_sts("none", &[]),
        mta_sts("testing", &[MX]),
        mta_sts("enforce", &[MX]),
        mta_sts("enforce", &["other.example.org"]),
        failed_mta_sts(TlsFailure::StsPolicyFetchError),
    ];
    for level in LEVELS {
        for mta_sts in &mta_sts_states {
            for dane in [no_dane(), usable_dane(), unusable_dane(), failed_dane()] {
                let decided = decision(level, mta_sts, dane.clone());
                let context = format!("{level:?}, {mta_sts:?}, {dane:?}");
                let requirements = &decided.requirements;
                if level == TlsLevel::None {
                    assert_eq!(requirements.tls, TlsUse::Disabled, "{context}");
                    continue;
                }

                let is_strict = requirements.tls == TlsUse::Required;
                assert_ne!(requirements.tls, TlsUse::Disabled, "{context}");
                assert!(is_strict || level == TlsLevel::May, "{context}");
                assert!(is_enforced(requirements) || level != TlsLevel::Verify, "{context}");
                assert_eq!(decided.allows_plaintext(), !is_strict, "{context}");
                assert!(decided.blocked.is_none() || is_strict, "{context}");
                match dane {
                    DaneLookup::Usable(_) => assert_eq!(decided.kind, TlsPolicyKind::Dane, "{context}"),
                    DaneLookup::NotApplicable(_) => assert_ne!(decided.kind, TlsPolicyKind::Dane, "{context}"),
                    _ => assert!(decided.blocked.is_some(), "{context}"),
                }
            }
        }
    }
}
