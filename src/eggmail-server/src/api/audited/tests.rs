use http::Method;

use super::{action_of, is_audited};

#[test]
fn an_action_is_named_after_what_changes() {
    for (method, path, expected) in [
        (Method::POST, "/people", "people.add"),
        (Method::PATCH, "/people/{id}", "people.change"),
        (Method::DELETE, "/people/{id}", "people.remove"),
        (Method::POST, "/people/{id}/reset-password", "people.reset-password"),
        (Method::PUT, "/mailboxes/{id}/members/{userId}", "mailboxes.members.change"),
        (Method::POST, "/admin/tenants", "tenants.add"),
        (Method::POST, "/domains/{id}/dkim/rotate", "domains.dkim.rotate"),
    ] {
        assert_eq!(action_of(&method, path), expected);
    }
}

#[test]
fn changes_are_audited_and_everyday_mail_is_not() {
    for (method, path) in [
        (Method::POST, "/people"),
        (Method::PUT, "/policy"),
        (Method::DELETE, "/webhooks/{id}"),
        (Method::POST, "/mail/app-passwords"),
        (Method::PUT, "/mail/mailboxes/{id}/forwarding"),
        (Method::POST, "/me/password"),
    ] {
        assert!(is_audited(&method, path), "{method} {path}");
    }

    for (method, path) in [
        (Method::GET, "/people"),
        (Method::POST, "/messages"),
        (Method::POST, "/mail/mailboxes/{id}/send"),
        (Method::POST, "/mail/mailboxes/{id}/messages/update"),
        (Method::POST, "/gateway/link-requests"),
    ] {
        assert!(!is_audited(&method, path), "{method} {path}");
    }
}
