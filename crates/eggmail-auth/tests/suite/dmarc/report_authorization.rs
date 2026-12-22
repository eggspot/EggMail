use std::sync::Arc;

use eggmail_auth::dmarc::ReportAuthorization::{self, Authorized, NotApplicable, NotAuthorized, TemporaryError};
use eggmail_auth::dmarc::report_authorizer::authorization_record_name;
use eggmail_auth::dmarc::{ReportAuthorizer, ReportUri};

use crate::troubled_dns::UnreachableDns;
use crate::zone::zone;

fn uri(text: &str) -> ReportUri {
    ReportUri::parse(text).expect(text)
}

async fn check(lines: &[&str], destination: &str) -> ReportAuthorization {
    ReportAuthorizer::new(zone(lines)).check("example.com", &uri(destination)).await
}

#[tokio::test]
async fn the_same_organization_needs_no_authorization_record() {
    let authorizer = ReportAuthorizer::new(Arc::new(UnreachableDns));
    let cases = [
        ("example.com", "mailto:dmarc@reports.example.com"),
        ("mail.example.co.uk", "mailto:dmarc@example.co.uk"),
    ];
    for (policy_domain, destination) in cases {
        assert_eq!(authorizer.check(policy_domain, &uri(destination)).await, Authorized, "{destination}");
    }
}

#[test]
fn the_authorization_record_is_named_after_both_domains() {
    let name = authorization_record_name("Example.COM.", "ThirdParty.net");
    assert_eq!(name, "example.com._report._dmarc.thirdparty.net");
}

#[tokio::test]
async fn another_organization_has_to_publish_an_authorization_record() {
    let cases: [(&[&str], ReportAuthorization); 5] = [
        (&[], NotAuthorized),
        (&["example.com._report._dmarc.thirdparty.net TXT v=DMARC1"], Authorized),
        (&["other.org._report._dmarc.thirdparty.net TXT v=DMARC1"], NotAuthorized),
        (&["example.com._report._dmarc.thirdparty.net TXT hello"], NotAuthorized),
        (&["example.com._report._dmarc.thirdparty.net SERVFAIL TXT"], TemporaryError),
    ];
    for (lines, expected) in cases {
        assert_eq!(check(lines, "mailto:r@thirdparty.net").await, expected, "{lines:?}");
    }
}

#[tokio::test]
async fn an_authorization_record_with_addresses_permits_only_those() {
    let lines = ["example.com._report._dmarc.thirdparty.net TXT v=DMARC1; rua=mailto:ok@thirdparty.net"];
    assert_eq!(check(&lines, "mailto:OK@thirdparty.net").await, Authorized);
    assert_eq!(check(&lines, "mailto:other@thirdparty.net").await, NotAuthorized);
}

#[tokio::test]
async fn an_unreachable_resolver_is_a_temporary_error() {
    let authorizer = ReportAuthorizer::new(Arc::new(UnreachableDns));
    assert_eq!(authorizer.check("example.com", &uri("mailto:r@thirdparty.net")).await, TemporaryError);
}

#[tokio::test]
async fn only_mail_addresses_can_be_authorized() {
    assert_eq!(check(&[], "https://example.com/report").await, NotApplicable);
}

#[tokio::test]
async fn a_list_is_reduced_to_its_authorized_addresses() {
    let authorizer = ReportAuthorizer::new(zone(&["example.com._report._dmarc.good.net TXT v=DMARC1"]));
    let destinations =
        ["mailto:a@example.com", "mailto:b@good.net", "mailto:c@evil.net", "https://example.com/x"].map(uri);
    let authorized = authorizer.authorized_of("example.com", &destinations).await;
    assert_eq!(authorized, destinations[..2]);
}
