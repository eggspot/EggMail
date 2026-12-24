use std::slice;

use DomainStatus::{Failed, Pending, TemporaryFailure, Verified, Verifying};
use eggmail_core::EmailAddress;
use eggmail_policy::{ReturnPath, SenderPolicy, SenderPolicyOptions, SenderRejection};
use eggmail_storage::records::{Domain, DomainStatus, Tenant};

use crate::support::{NOW, OTHER_TENANT, TENANT, domain};

const SHARED_BOUNCE_DOMAIN: &str = "bounce.eggmail.example";

fn tenant() -> Tenant {
    Tenant {
        id: TENANT,
        name: "Acme".to_owned(),
        slug: "acme".to_owned(),
        enabled: true,
        created_at: NOW,
        store_attachments: false,
        external_id: None,
        quota_bytes: None,
        policy_json: None,
        sending_address_id: None,
    }
}

fn policy() -> SenderPolicy {
    with(SenderPolicyOptions::default())
}

fn with(options: SenderPolicyOptions) -> SenderPolicy {
    SenderPolicy::new(options).expect("valid options")
}

fn address(text: &str) -> EmailAddress {
    EmailAddress::parse(text, false).expect("an address")
}

fn refusal(policy: &SenderPolicy, envelope: &str, header: Option<&str>, domains: &[Domain]) -> SenderRejection {
    policy.approve(&tenant(), &address(envelope), header, domains).expect_err("refused")
}

#[test]
fn a_verified_domain_may_send() {
    let domains = [domain("example.com", Verified)];
    let approved = policy().approve(&tenant(), &address("noreply@example.com"), Some("example.com"), &domains);
    let approved = approved.expect("approved");
    assert_eq!(approved.domain, &domains[0]);
    assert!(!approved.is_failing_verification);
}

#[test]
fn unverified_and_failed_domains_are_refused_with_a_clear_reason() {
    let cases = [
        (Pending, "sender_domain_not_verified"),
        (Verifying, "sender_domain_not_verified"),
        (Failed, "sender_domain_verification_failed"),
    ];
    for (status, code) in cases {
        let refused = refusal(&policy(), "a@example.com", Some("example.com"), &[domain("example.com", status)]);
        assert_eq!((refused.code, refused.smtp_code, refused.enhanced_code), (code, 550, "5.7.1"));
        assert!(!refused.is_temporary());
        assert!(refused.message.contains("'example.com'"), "{}", refused.message);
    }
}

#[test]
fn a_domain_with_failing_records_still_sends_and_says_so() {
    let domains = [domain("example.com", Verified), domain("other.com", TemporaryFailure)];
    for (envelope, header) in [("a@other.com", "example.com"), ("a@example.com", "other.com")] {
        let approved = policy().approve(&tenant(), &address(envelope), Some(header), &domains).expect("approved");
        assert!(approved.is_failing_verification);
        assert_eq!(approved.domain.name, header);
    }
}

#[test]
fn a_paused_domain_may_not_send() {
    let paused = |status| [Domain { sending_paused: true, ..domain("example.com", status) }];
    for (status, code) in [(Verified, "sending_paused"), (Failed, "sender_domain_verification_failed")] {
        assert_eq!(refusal(&policy(), "a@example.com", Some("example.com"), &paused(status)).code, code);
    }
}

#[test]
fn a_domain_nobody_registered_for_this_account_is_refused() {
    let of_another_tenant = Domain { tenant_id: OTHER_TENANT, ..domain("example.com", Verified) };
    let refused = refusal(&policy(), "a@example.com", Some("example.com"), &[of_another_tenant]);
    assert_eq!((refused.code, refused.smtp_code), ("sender_domain_not_registered", 550));
    let refused = refusal(&policy(), "a@unknown.org", Some("unknown.org"), &[domain("example.com", Verified)]);
    assert_eq!(refused.code, "sender_domain_not_registered");
}

#[test]
fn both_the_from_header_and_the_envelope_sender_must_be_owned() {
    let domains = [domain("example.com", Verified)];
    let spoofed_header = refusal(&policy(), "bounce@example.com", Some("spoofed.org"), &domains);
    assert!(spoofed_header.message.contains("From header"), "{}", spoofed_header.message);
    let foreign_envelope = refusal(&policy(), "x@elsewhere.net", Some("example.com"), &domains);
    assert!(foreign_envelope.message.contains("envelope sender"), "{}", foreign_envelope.message);

    let relaxed = with(SenderPolicyOptions { requires_owned_envelope_domain: false, ..Default::default() });
    let approved = relaxed.approve(&tenant(), &address("x@elsewhere.net"), Some("example.com"), &domains);
    assert_eq!(approved.expect("approved").domain.name, "example.com");
}

#[test]
fn a_message_without_a_from_domain_is_judged_by_its_envelope() {
    let domains = [domain("example.com", Verified)];
    for header in [None, Some("  ")] {
        assert!(policy().approve(&tenant(), &address("a@example.com"), header, &domains).is_ok());
    }
    assert!(policy().approve(&tenant(), &address("a@example.com"), Some("."), &domains).is_err());
}

#[test]
fn subdomains_belong_to_their_closest_registered_parent() {
    let parent = domain("example.com", Verified);
    let child = |status| domain("mail.example.com", status);
    let sender = address("a@mail.example.com");
    let approve = |header, domains: &[Domain]| {
        policy().approve(&tenant(), &sender, Some(header), domains).map(|approved| approved.domain.name.clone())
    };
    assert_eq!(approve("news.mail.example.com", slice::from_ref(&parent)).as_deref(), Ok("example.com"));
    let with_child = [parent.clone(), child(Verified)];
    assert_eq!(approve("mail.example.com", &with_child).as_deref(), Ok("mail.example.com"));
    let refused = approve("mail.example.com", &[parent, child(Pending)]).expect_err("the child is not verified");
    assert_eq!(refused.code, "sender_domain_not_verified");
}

#[test]
fn names_that_only_look_like_subdomains_are_refused() {
    let domains = [domain("example.com", Verified)];
    for name in ["notexample.com", "example.com.evil.org", "xample.com", "com"] {
        assert!(policy().approve(&tenant(), &address(&format!("a@{name}")), Some(name), &domains).is_err(), "{name}");
    }
}

#[test]
fn subdomains_can_be_turned_off() {
    let strict = with(SenderPolicyOptions { allows_subdomains: false, ..Default::default() });
    let domains = [domain("example.com", Verified)];
    assert!(strict.approve(&tenant(), &address("a@mail.example.com"), Some("mail.example.com"), &domains).is_err());
    assert!(strict.approve(&tenant(), &address("a@example.com"), Some("example.com"), &domains).is_ok());
}

#[test]
fn the_case_of_a_domain_does_not_matter() {
    let domains = [domain("example.com", Verified)];
    assert!(policy().approve(&tenant(), &address("a@Example.COM"), Some("EXAMPLE.com"), &domains).is_ok());
}

#[test]
fn a_disabled_account_may_not_send() {
    let disabled = Tenant { enabled: false, ..tenant() };
    let domains = [domain("example.com", Verified)];
    let refused = policy().approve(&disabled, &address("a@example.com"), Some("example.com"), &domains);
    assert_eq!(refused.expect_err("refused").code, "tenant_disabled");
}

#[test]
fn an_empty_envelope_sender_is_refused_unless_allowed() {
    let domains = [domain("example.com", Verified)];
    let approve = |policy: SenderPolicy, header| {
        policy.approve(&tenant(), &EmailAddress::null(), header, &domains).map(drop).map_err(|refused| refused.code)
    };
    assert_eq!(approve(policy(), Some("example.com")), Err("null_sender_not_allowed"));
    let lenient = with(SenderPolicyOptions { allows_null_envelope_sender: true, ..Default::default() });
    assert_eq!(approve(lenient, Some("example.com")), Ok(()));
    assert_eq!(approve(lenient, None), Err("sender_required"));
}

#[test]
fn too_many_recipients_get_a_temporary_refusal_so_clients_split_the_message() {
    let policy_for_three = with(SenderPolicyOptions { max_recipients_per_message: 3, ..Default::default() });
    assert!(policy_for_three.check_recipient_count(3).is_ok());
    let refused = policy_for_three.check_recipient_count(4).expect_err("refused");
    assert_eq!((refused.code, refused.smtp_code, refused.enhanced_code), ("too_many_recipients", 452, "4.5.3"));
    assert!(refused.is_temporary());
    assert_eq!(refused.message, "Too many recipients: at most 3 per message.");
    assert!(policy().check_recipient_count(100).is_ok());
    assert!(policy().check_recipient_count(101).is_err());
    let for_nobody = SenderPolicyOptions { max_recipients_per_message: 0, ..Default::default() };
    assert!(SenderPolicy::new(for_nobody).is_err());
}

#[test]
fn bounces_go_to_the_customers_own_host_once_it_is_verified() {
    let with_host = |host: &str, is_verified| Domain {
        return_path_host: Some(host.to_owned()),
        return_path_verified: is_verified,
        ..domain("example.com", Verified)
    };
    let dedicated = ReturnPath::select(Some(&with_host("Bounces.Example.com.", true)), SHARED_BOUNCE_DOMAIN);
    assert_eq!(dedicated, ReturnPath { host: "bounces.example.com".to_owned(), is_dedicated: true });

    let shared = ReturnPath { host: SHARED_BOUNCE_DOMAIN.to_owned(), is_dedicated: false };
    let unverified = with_host("bounces.example.com", false);
    let blank = with_host("  ", true);
    let without_host = domain("example.com", Verified);
    for sending_domain in [None, Some(&unverified), Some(&blank), Some(&without_host)] {
        assert_eq!(ReturnPath::select(sending_domain, "Bounce.EggMail.example."), shared);
    }
}
