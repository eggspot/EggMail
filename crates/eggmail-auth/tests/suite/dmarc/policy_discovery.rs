use std::sync::Arc;

use eggmail_auth::dmarc::record::MAX_RECORD_LENGTH;
use eggmail_auth::dmarc::{DmarcEvaluation, DmarcEvaluator, DmarcPolicy, DmarcStatus, PolicyLookup};
use eggmail_auth::spf::SpfStatus;

use crate::dmarc::support::{evaluate, evaluator, input, input_with_spf};
use crate::troubled_dns::UnreachableDns;

async fn evaluate_unauthenticated(lines: &[&str], from_domain: &str) -> DmarcEvaluation {
    evaluate(lines, &input(from_domain)).await
}

#[tokio::test]
async fn a_record_at_the_from_domain_is_used_directly() {
    let lines =
        ["_dmarc.mail.example.com TXT v=DMARC1; p=reject; sp=none", "_dmarc.example.com TXT v=DMARC1; p=none"];
    let evaluation = evaluate_unauthenticated(&lines, "mail.example.com").await;
    assert_eq!(evaluation.applied_policy, Some(DmarcPolicy::Reject));
    assert_eq!(evaluation.disposition, DmarcPolicy::Reject);
    assert_eq!(evaluation.policy_domain.as_deref(), Some("mail.example.com"));
    assert!(!evaluation.used_organizational_record && !evaluation.applied_subdomain_policy);
}

#[tokio::test]
async fn a_subdomain_falls_back_to_the_subdomain_policy_of_its_organization() {
    let lines = ["_dmarc.example.com TXT v=DMARC1; p=reject; sp=quarantine"];
    let evaluation = evaluate_unauthenticated(&lines, "a.b.example.com").await;
    assert_eq!(evaluation.status, DmarcStatus::Fail);
    assert_eq!(evaluation.applied_policy, Some(DmarcPolicy::Quarantine));
    assert_eq!(evaluation.disposition, DmarcPolicy::Quarantine);
    assert!(evaluation.used_organizational_record && evaluation.applied_subdomain_policy);
    assert_eq!(evaluation.policy_domain.as_deref(), Some("example.com"));
    assert_eq!(evaluation.organizational_domain, "example.com");
    assert_eq!(evaluation.from_domain, "a.b.example.com");
}

#[tokio::test]
async fn a_subdomain_uses_the_domain_policy_when_there_is_no_subdomain_policy() {
    let evaluation =
        evaluate_unauthenticated(&["_dmarc.example.com TXT v=DMARC1; p=reject"], "sub.example.com").await;
    assert_eq!(evaluation.applied_policy, Some(DmarcPolicy::Reject));
    assert!(evaluation.applied_subdomain_policy);
}

#[tokio::test]
async fn the_organizational_domain_itself_uses_the_domain_policy() {
    let lines = ["_dmarc.example.com TXT v=DMARC1; p=reject; sp=none"];
    let evaluation = evaluate_unauthenticated(&lines, "example.com").await;
    assert_eq!(evaluation.applied_policy, Some(DmarcPolicy::Reject));
    assert!(!evaluation.applied_subdomain_policy && !evaluation.used_organizational_record);
}

#[tokio::test]
async fn a_subdomain_policy_of_none_lets_failing_subdomain_mail_through() {
    let lines = ["_dmarc.example.com TXT v=DMARC1; p=reject; sp=none"];
    let evaluation = evaluate_unauthenticated(&lines, "news.example.com").await;
    assert_eq!((evaluation.status, evaluation.disposition), (DmarcStatus::Fail, DmarcPolicy::None));
}

#[tokio::test]
async fn the_public_suffix_list_decides_where_the_fallback_looks() {
    let cases = [
        (
            ["_dmarc.example.co.uk TXT v=DMARC1; p=reject", "_dmarc.co.uk TXT v=DMARC1; p=none"],
            "mail.eu.example.co.uk",
            "example.co.uk",
            DmarcPolicy::Reject,
        ),
        (
            ["_dmarc.github.io TXT v=DMARC1; p=reject", "_dmarc.alice.github.io TXT v=DMARC1; p=none"],
            "www.alice.github.io",
            "alice.github.io",
            DmarcPolicy::None,
        ),
    ];
    for (lines, from_domain, policy_domain, policy) in cases {
        let evaluation = evaluate_unauthenticated(&lines, from_domain).await;
        assert_eq!(evaluation.policy_domain.as_deref(), Some(policy_domain), "{from_domain}");
        assert_eq!(evaluation.applied_policy, Some(policy), "{from_domain}");
    }
}

#[tokio::test]
async fn without_a_record_there_is_no_policy() {
    let evaluation = evaluate_unauthenticated(&[], "mail.example.com").await;
    assert_eq!((evaluation.status, evaluation.disposition), (DmarcStatus::None, DmarcPolicy::None));
    assert_eq!(evaluation.record, None);
    assert_eq!(evaluation.status.name(), "none");
}

#[tokio::test]
async fn other_txt_records_at_the_from_domain_do_not_stop_the_fallback() {
    let lines = ["_dmarc.mail.example.com TXT hello", "_dmarc.example.com TXT v=DMARC1; p=quarantine"];
    let evaluation = evaluate_unauthenticated(&lines, "mail.example.com").await;
    assert_eq!(evaluation.policy_domain.as_deref(), Some("example.com"));
}

#[tokio::test]
async fn several_records_mean_no_policy_and_no_fallback() {
    let at_the_from_domain = [
        "_dmarc.mail.example.com TXT v=DMARC1; p=reject",
        "_dmarc.mail.example.com TXT v=DMARC1; p=none",
        "_dmarc.example.com TXT v=DMARC1; p=reject",
    ];
    let at_the_organizational_domain =
        ["_dmarc.example.com TXT v=DMARC1; p=reject", "_dmarc.example.com TXT v=DMARC1; p=none"];
    for lines in [&at_the_from_domain[..], &at_the_organizational_domain[..]] {
        let evaluation = evaluate_unauthenticated(lines, "mail.example.com").await;
        assert_eq!(evaluation.status, DmarcStatus::None, "{lines:?}");
        assert!(evaluation.reason.is_some_and(|reason| reason.contains("multiple")), "{lines:?}");
    }
}

#[tokio::test]
async fn other_txt_records_do_not_count_as_several_records() {
    let lines = [
        "_dmarc.example.com TXT v=spf1 -all",
        "_dmarc.example.com TXT v=DMARC1; p=reject",
        "_dmarc.example.com TXT hello",
    ];
    let evaluation = evaluate_unauthenticated(&lines, "example.com").await;
    assert_eq!(evaluation.applied_policy, Some(DmarcPolicy::Reject));
}

#[tokio::test]
async fn an_invalid_record_means_no_policy_and_no_fallback() {
    let lines =
        ["_dmarc.mail.example.com TXT v=DMARC1; p=banana", "_dmarc.example.com TXT v=DMARC1; p=reject"];
    let evaluation = evaluate_unauthenticated(&lines, "mail.example.com").await;
    assert_eq!(evaluation.status, DmarcStatus::None);
    assert!(evaluation.reason.is_some_and(|reason| reason.contains("invalid")));
}

#[tokio::test]
async fn an_invalid_policy_with_a_report_address_only_monitors() {
    let lines = ["_dmarc.example.com TXT v=DMARC1; p=banana; rua=mailto:r@example.com"];
    let evaluation = evaluate_unauthenticated(&lines, "example.com").await;
    assert_eq!((evaluation.status, evaluation.disposition), (DmarcStatus::Fail, DmarcPolicy::None));
    assert!(evaluation.record.is_some_and(|record| record.is_monitoring_fallback));
}

#[tokio::test]
async fn a_failed_lookup_is_a_temporary_error_without_fallback() {
    let at_the_from_domain =
        ["_dmarc.mail.example.com SERVFAIL TXT", "_dmarc.example.com TXT v=DMARC1; p=reject"];
    let at_the_organizational_domain = ["_dmarc.example.com SERVFAIL TXT"];
    for lines in [&at_the_from_domain[..], &at_the_organizational_domain[..]] {
        let evaluation = evaluate_unauthenticated(lines, "mail.example.com").await;
        assert_eq!(evaluation.status, DmarcStatus::TempError, "{lines:?}");
        assert_eq!(evaluation.status.name(), "temperror");
        assert_eq!(evaluation.disposition, DmarcPolicy::None, "{lines:?}");
    }
}

#[tokio::test]
async fn an_unreachable_resolver_is_a_temporary_error() {
    let evaluation = DmarcEvaluator::new(Arc::new(UnreachableDns)).evaluate(&input("example.com")).await;
    assert_eq!(evaluation.status, DmarcStatus::TempError);
}

#[tokio::test]
async fn an_unusable_from_domain_is_a_permanent_error() {
    for from_domain in ["", "  ", "bad..domain", "[192.0.2.1]", "exa mple.com"] {
        let evaluation = evaluate_unauthenticated(&[], from_domain).await;
        assert_eq!(evaluation.status, DmarcStatus::PermError, "{from_domain:?}");
        assert_eq!(evaluation.status.name(), "permerror");
    }
}

#[tokio::test]
async fn case_and_a_trailing_dot_of_the_from_domain_do_not_matter() {
    let message = input_with_spf("MAIL.Example.COM.", SpfStatus::Pass, "mail.example.com");
    let evaluation = evaluate(&["_dmarc.example.com TXT v=DMARC1; p=reject"], &message).await;
    assert_eq!((evaluation.status, evaluation.from_domain.as_str()), (DmarcStatus::Pass, "mail.example.com"));
}

#[tokio::test]
async fn a_policy_can_be_looked_up_once_and_applied_later() {
    let evaluator = evaluator(&["_dmarc.example.com TXT v=DMARC1; p=quarantine"]);
    let lookup = evaluator.find_policy("example.com").await;
    assert!(matches!(&lookup, PolicyLookup::Found(policy) if policy.domain == "example.com"));
    assert_eq!(evaluator.apply(&input("example.com"), &lookup).disposition, DmarcPolicy::Quarantine);
}

#[tokio::test]
async fn a_record_over_the_length_limit_means_no_policy() {
    let line = format!("_dmarc.example.com TXT v=DMARC1; p=reject; x={}", "a".repeat(MAX_RECORD_LENGTH));
    assert_eq!(evaluate_unauthenticated(&[&line], "example.com").await.status, DmarcStatus::None);
}
