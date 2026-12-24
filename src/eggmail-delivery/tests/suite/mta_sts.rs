use std::time::Duration;

use eggmail_core::https::{HttpsError, HttpsResponse};
use eggmail_storage::records::MessageEventType;
use eggmail_testkit::{FakeMailHost, HostBehaviour, StartTlsConduct, https_response};
use eggmail_tls::reporting::PolicyTotals;
use eggmail_tls::{PolicyType, TlsFailure};

use crate::lab::{BROKEN_HANDSHAKES, Lab, LabOptions, Presented};
use crate::rig::{MINUTE, MX_HOST, RECIPIENT};

const HOUR: Duration = Duration::from_secs(3600);
const POLICY_PATH: &str = "/.well-known/mta-sts.txt";

async fn lab_with_policy(mode: &str, presented: Presented) -> (Lab, FakeMailHost) {
    let (lab, host) = Lab::with_tls_host(LabOptions::default(), presented).await;
    lab.publish_mta_sts("v1", mode, &[MX_HOST]);
    (lab, host)
}

fn failures(policy: &PolicyTotals) -> Vec<TlsFailure> {
    policy.failure_details.iter().map(|detail| detail.session.failure).collect()
}

fn counts(policy: &PolicyTotals) -> (u64, u64) {
    (policy.successes, policy.failures)
}

#[tokio::test]
async fn an_enforced_policy_is_met_by_a_listed_host_with_a_valid_certificate_and_reported_as_a_success() {
    let (lab, host) = lab_with_policy("enforce", Presented::Valid).await;
    let tls = lab.deliver_over_tls(RECIPIENT).await;
    assert!(host.only_message().is_encrypted && tls.verified);
    assert_eq!(tls.policy_applied.as_deref(), Some("MtaStsEnforce"));

    let reported = lab.reported_policy();
    assert_eq!((counts(&reported), reported.policy.policy_type), ((1, 0), PolicyType::Sts));
    assert!(reported.policy.lines.iter().any(|line| line == "mode: enforce"), "{:?}", reported.policy.lines);
    assert_eq!(reported.policy.mx_hosts, [MX_HOST]);
    let requests = lab.policy_server.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.ends_with(&format!("mta-sts.dest.example{POLICY_PATH}")), "{}", requests[0].url);
}

#[tokio::test]
async fn an_enforced_policy_keeps_mail_from_a_host_it_does_not_list() {
    let (lab, host) = lab_with_policy("enforce", Presented::Valid).await;
    lab.publish_mta_sts("v1", "enforce", &["*.mail.other.example"]);
    let (_, deferred) = lab.defer(RECIPIENT).await;
    assert_eq!(deferred.enhanced_code.as_deref(), Some("4.7.5"));
    assert!(deferred.message.expect("a reason").contains("MTA-STS"));
    assert_eq!(host.connection_count(), 0);

    let reported = lab.reported_policy();
    assert_eq!((counts(&reported), failures(&reported)), ((0, 1), vec![TlsFailure::ValidationFailure]));
    assert_eq!(reported.failure_details[0].session.mx_host, MX_HOST);
}

#[tokio::test]
async fn an_enforced_policy_names_what_is_wrong_with_a_certificate_and_lets_the_mail_through_once_it_is_replaced() {
    let flaws = [
        (Presented::ForAnotherName, TlsFailure::CertificateHostMismatch),
        (Presented::Expired, TlsFailure::CertificateExpired),
        (Presented::FromAnUnknownAuthority, TlsFailure::CertificateNotTrusted),
    ];
    for (presented, failure) in flaws {
        let (lab, host) = lab_with_policy("enforce", presented).await;
        let (message_id, _) = lab.defer(RECIPIENT).await;
        assert!(host.messages().is_empty());
        let reported = lab.reported_policy();
        assert_eq!((counts(&reported), failures(&reported)), ((0, 1), vec![failure]));

        lab.present(&host, Presented::Valid);
        lab.retry_and_deliver(message_id).await;
        assert!(host.only_message().is_encrypted);
        assert_eq!(lab.reported_policy().successes, 1);
    }
}

#[tokio::test]
async fn an_enforced_policy_never_accepts_plaintext_from_the_start_or_later() {
    let (lab, host) = Lab::with_default_host().await;
    lab.publish_mta_sts("v1", "enforce", &[MX_HOST]);
    lab.defer(RECIPIENT).await;
    assert!(host.messages().is_empty());
    assert_eq!(failures(&lab.reported_policy()), [TlsFailure::StarttlsNotSupported]);

    let (lab, host) = lab_with_policy("enforce", Presented::Valid).await;
    lab.deliver("one@dest.example").await;
    host.change(|behaviour| behaviour.certificates = None);
    host.drop_connections();
    lab.defer("two@dest.example").await;
    assert!(host.only_message().is_encrypted);
    let reported = lab.reported_policy();
    assert_eq!((counts(&reported), failures(&reported)), ((1, 1), vec![TlsFailure::StarttlsNotSupported]));
}

#[tokio::test]
async fn an_enforced_policy_skips_an_unlisted_host_however_much_the_records_prefer_it() {
    let (lab, host) = lab_with_policy("enforce", Presented::Valid).await;
    let certificate = lab.certificate_for("mx.rogue.example").for_server();
    let rogue = lab.add_host("mx.rogue.example", HostBehaviour::with_certificates(certificate)).await;
    lab.rig.dns.mx("dest.example", 1, "mx.rogue.example");
    lab.deliver(RECIPIENT).await;
    assert_eq!((rogue.connection_count(), host.messages().len()), (0, 1));
}

#[tokio::test]
async fn an_enforced_policy_is_not_given_up_when_the_handshake_breaks() {
    for conduct in BROKEN_HANDSHAKES {
        let (lab, host) = lab_with_policy("enforce", Presented::Valid).await;
        host.change(|behaviour| behaviour.start_tls = conduct);
        lab.defer(RECIPIENT).await;
        assert_eq!((host.messages().len(), host.connection_count()), (0, 1), "{conduct:?}");
        assert_eq!(counts(&lab.reported_policy()), (0, 1), "{conduct:?}");
    }
}

#[tokio::test]
async fn a_policy_in_testing_delivers_anyway_and_reports_what_enforcing_it_would_have_stopped() {
    let (lab, host) = lab_with_policy("testing", Presented::ForAnotherName).await;
    let tls = lab.deliver_over_tls(RECIPIENT).await;
    assert!(host.only_message().is_encrypted);
    assert_eq!(tls.policy_applied.as_deref(), Some("MtaStsTesting"));
    let reported = lab.reported_policy();
    assert_eq!((counts(&reported), failures(&reported)), ((0, 1), vec![TlsFailure::CertificateHostMismatch]));

    let (lab, host) = lab_with_policy("testing", Presented::Valid).await;
    lab.publish_mta_sts("v1", "testing", &["mx.somewhere-else.example"]);
    lab.deliver(RECIPIENT).await;
    assert_eq!(host.messages().len(), 1);
    let reported = lab.reported_policy();
    assert_eq!((counts(&reported), failures(&reported)), ((0, 1), vec![TlsFailure::ValidationFailure]));

    let (lab, _host) = lab_with_policy("testing", Presented::Valid).await;
    lab.deliver(RECIPIENT).await;
    assert_eq!(counts(&lab.reported_policy()), (1, 0));

    let (lab, host) = lab_with_policy("testing", Presented::Valid).await;
    host.change(|behaviour| behaviour.start_tls = StartTlsConduct::ClosesAfterItsReply);
    lab.deliver(RECIPIENT).await;
    assert!(!host.only_message().is_encrypted);
    assert_eq!(counts(&lab.reported_policy()), (0, 1));
}

#[tokio::test]
async fn a_policy_with_mode_none_asks_for_nothing_and_is_not_reported() {
    let (lab, host) = lab_with_policy("none", Presented::ForAnotherName).await;
    lab.deliver(RECIPIENT).await;
    assert_eq!(host.messages().len(), 1);
    assert!(lab.reported_policies().is_empty());
}

#[tokio::test]
async fn a_policy_that_cannot_be_fetched_stops_no_mail_and_is_asked_for_again_after_five_minutes() {
    let policy = |version: &str| format!("version: {version}\r\nmode: enforce\r\nmx: {MX_HOST}\r\nmax_age: 86400\r\n");
    let text = |body: String| Ok(https_response(200, "text/plain", body));
    let answers: [Result<HttpsResponse, HttpsError>; 8] = [
        Ok(https_response(404, "text/plain", "")),
        Ok(https_response(302, "text/plain", policy("STSv1"))),
        Ok(https_response(200, "text/html", "<html>version: STSv1</html>")),
        text("this is not a policy".to_owned()),
        text(format!("{}{}", policy("STSv1"), "#".repeat(70_000))),
        text(policy("STSv2")),
        Err(HttpsError::InvalidCertificate),
        Err(HttpsError::Connection),
    ];
    for answer in answers {
        let (lab, host) = lab_with_policy("enforce", Presented::ForAnotherName).await;
        let failing = answer.clone();
        lab.policy_server.answer_with(move |_| failing.clone());
        let tls = lab.deliver_over_tls("one@dest.example").await;
        assert_eq!(tls.policy_applied.as_deref(), Some("Opportunistic"), "{answer:?}");
        lab.deliver("two@dest.example").await;
        assert_eq!(lab.policy_server.request_count(), 1, "{answer:?}");

        lab.advance(6 * MINUTE);
        lab.deliver("three@dest.example").await;
        assert_eq!((lab.policy_server.request_count(), host.messages().len()), (2, 3), "{answer:?}");
    }
}

#[tokio::test]
async fn a_known_policy_protects_the_domain_until_its_maximum_age_while_the_new_one_cannot_be_fetched() {
    let (lab, host) = lab_with_policy("enforce", Presented::Valid).await;
    lab.deliver("one@dest.example").await;

    lab.publish_mta_sts("v2", "enforce", &[MX_HOST]);
    lab.policy_server.answer_with(|_| Ok(https_response(404, "text/plain", "")));
    lab.present(&host, Presented::ForAnotherName);
    host.drop_connections();
    lab.advance(2 * HOUR);
    let (message_id, _) = lab.defer("two@dest.example").await;
    assert_eq!(host.messages().len(), 1);

    lab.retry_wait(message_id, 1).await;
    lab.advance(30 * HOUR);
    lab.rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(host.messages().len(), 2);
}

#[tokio::test]
async fn a_policy_is_fetched_again_when_its_id_changes_or_after_a_day() {
    let (lab, _host) = lab_with_policy("testing", Presented::Valid).await;
    lab.deliver("a@dest.example").await;
    lab.advance(3 * HOUR);
    lab.deliver("b@dest.example").await;
    assert_eq!(lab.policy_server.request_count(), 1);

    lab.publish_mta_sts("v2", "enforce", &[MX_HOST]);
    let tls = lab.deliver_over_tls("c@dest.example").await;
    assert_eq!(tls.policy_applied.as_deref(), Some("MtaStsEnforce"));
    assert_eq!(lab.policy_server.request_count(), 2);

    lab.advance(25 * HOUR);
    lab.deliver("d@dest.example").await;
    assert_eq!(lab.policy_server.request_count(), 3);
}

#[tokio::test]
async fn the_patterns_of_a_policy_decide_which_hosts_get_mail() {
    let cases = [
        ("*.dest.example", "mail.dest.example", true),
        ("*.dest.example", "a.b.dest.example", false),
        ("MAIL.DEST.EXAMPLE", "mail.dest.example", true),
        ("dest.example", "mail.dest.example", false),
    ];
    for (pattern, host_name, is_listed) in cases {
        let lab = Lab::start(LabOptions::default()).await;
        let certificate = lab.certificate_for(host_name).for_server();
        let host = lab.add_host(host_name, HostBehaviour::with_certificates(certificate)).await;
        lab.rig.dns.remove("dest.example").mx("dest.example", 10, host_name);
        lab.publish_mta_sts("v1", "enforce", &[pattern]);
        if is_listed {
            lab.deliver(RECIPIENT).await;
        } else {
            lab.defer(RECIPIENT).await;
        }
        assert_eq!(host.messages().len(), usize::from(is_listed), "{pattern} {host_name}");
    }
}
