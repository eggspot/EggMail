use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{LogLevel, SecretProtector, SecretPurpose, ids};
use eggmail_delivery::TlsPolicyTable;
use eggmail_storage::records::{MessageEventType, RelayRoute, TlsPolicy, TlsPolicyLevel};
use eggmail_testkit::{PlainSecrets, RecordedLog};
use eggmail_tls::{TlsLevel, TlsPreferences};

use crate::rig::{
    MINUTE, MX_HOST, RECIPIENT, RELAY_USER, RemoteOptions, RepairableSecrets, Rig, RigOptions, eventually,
};

const OFFERS_TLS: RemoteOptions =
    RemoteOptions { offers_smtp_utf8: true, offers_eight_bit_mime: true, offers_start_tls: true };

fn relay(name: &str, port: u16, tls_mode: &str, domain: &str) -> RelayRoute {
    RelayRoute {
        id: ids::new_id(),
        name: name.to_owned(),
        host: MX_HOST.to_owned(),
        port,
        tls_mode: tls_mode.to_owned(),
        user_name: None,
        password_protected: None,
        priority: 10,
        enabled: true,
        domains: vec![domain.to_owned()],
        sending_domains: Vec::new(),
    }
}

fn with_password(route: &RelayRoute, password: &str) -> RelayRoute {
    let protected = PlainSecrets.protect(password.as_bytes(), SecretPurpose::RelayPassword);
    RelayRoute {
        user_name: Some(RELAY_USER.to_owned()),
        password_protected: Some(protected.expect("a protected password")),
        ..route.clone()
    }
}

fn policy(domain_pattern: &str, level: TlsPolicyLevel) -> TlsPolicy {
    TlsPolicy { id: ids::new_id(), domain_pattern: domain_pattern.to_owned(), level }
}

fn often_refreshed() -> RigOptions {
    RigOptions::refreshing_every(Duration::from_millis(50))
}

async fn save_route(rig: &Rig, route: &RelayRoute) {
    rig.config().upsert_relay_route(route).await.expect("the route is saved");
    rig.until_config_is_reloaded().await;
}

async fn save_policy(rig: &Rig, policy: &TlsPolicy) {
    rig.config().upsert_tls_policy(policy).await.expect("the policy is saved");
    rig.until_config_is_reloaded().await;
}

#[tokio::test]
async fn a_relay_that_is_added_or_removed_while_the_engine_runs_counts_after_the_next_refresh() {
    let rig = Rig::start(RigOptions { has_direct_route: false, ..often_refreshed() }).await;
    let route = relay("backup", rig.remote.mx_port(), "none", "dest.example");
    save_route(&rig, &route).await;
    assert_eq!(rig.deliver_to(&[RECIPIENT]).await.route.as_deref(), Some("backup"));

    rig.config().delete_relay_route(route.id).await.expect("the route is deleted");
    rig.until_config_is_reloaded().await;
    let without_relay = rig.send_to(&["other@dest.example"]).await;
    rig.event(without_relay, MessageEventType::Deferred).await;
    assert_eq!(rig.remote.messages().len(), 1);
}

#[tokio::test]
async fn a_route_serves_only_the_domains_it_lists_and_a_refresh_can_be_requested() {
    let options = RigOptions::refreshing_every(60 * MINUTE);
    let rig = Rig::start(RigOptions { has_direct_route: false, ..options }).await;
    eventually("the first refresh", async || rig.engine.config_refresh_count() == 1).await;
    let port = rig.remote.mx_port();
    for (route, refreshes) in
        [(relay("partner-only", port, "none", "partner.example"), 2), (relay("wildcard", port, "none", "*.example"), 3)]
    {
        rig.config().upsert_relay_route(&route).await.expect("the route is saved");
        rig.engine.request_config_refresh();
        eventually("refreshed", async || rig.engine.config_refresh_count() == refreshes).await;
        if route.name == "partner-only" {
            let without_relay = rig.send_to(&[RECIPIENT]).await;
            rig.event(without_relay, MessageEventType::Deferred).await;
            assert!(rig.remote.messages().is_empty());
        }
    }

    assert_eq!(rig.deliver_to(&["second@dest.example"]).await.route.as_deref(), Some("wildcard"));
}

#[tokio::test]
async fn mail_of_a_sending_domain_leaves_through_its_own_relay_though_it_could_go_directly() {
    let rig = Rig::start(often_refreshed()).await;
    let route = relay("gateway", rig.remote.mx_port(), "none", "*");
    for (sending_domain, recipient, expected) in
        [("elsewhere.example", "a@dest.example", "direct"), ("example.org", "b@dest.example", "gateway")]
    {
        let sending_domains = vec![sending_domain.to_owned()];
        save_route(&rig, &RelayRoute { sending_domains, ..route.clone() }).await;
        assert_eq!(rig.deliver_to(&[recipient]).await.route.as_deref(), Some(expected));
    }
}

#[tokio::test]
async fn a_tls_policy_changes_what_the_next_delivery_requires() {
    let rig = Rig::start(often_refreshed()).await;
    rig.deliver_to(&["a@dest.example"]).await;
    assert!(!rig.remote.only_message().is_encrypted);

    let encrypt = policy("dest.example", TlsPolicyLevel::Encrypt);
    save_policy(&rig, &encrypt).await;
    let refused = rig.send_to(&["b@dest.example"]).await;
    rig.event(refused, MessageEventType::Deferred).await;
    assert_eq!(rig.remote.messages().len(), 1);

    save_policy(&rig, &TlsPolicy { level: TlsPolicyLevel::May, ..encrypt }).await;
    rig.deliver_to(&["c@dest.example"]).await;
    assert_eq!(rig.remote.messages().len(), 2);
}

#[tokio::test]
async fn the_policy_of_a_domain_wins_over_the_one_for_every_domain() {
    let rig = Rig::start(often_refreshed()).await;
    save_policy(&rig, &policy("*", TlsPolicyLevel::Verify)).await;
    save_policy(&rig, &policy("dest.example", TlsPolicyLevel::None)).await;
    rig.deliver_to(&[RECIPIENT]).await;
    assert!(!rig.remote.only_message().is_encrypted);
}

#[test]
fn the_most_specific_pattern_decides_the_tls_level_of_a_domain() {
    let table = TlsPolicyTable::new(TlsPreferences::default());
    let subdomains = policy("*.Bank.example", TlsPolicyLevel::Verify);
    let deeper = policy("*.test.bank.example", TlsPolicyLevel::None);
    let exact = policy("bank.example.", TlsPolicyLevel::Encrypt);
    let anything = policy("*", TlsPolicyLevel::Encrypt);
    let cases = [
        (vec![], "bank.example", TlsLevel::May),
        (vec![subdomains.clone()], "mail.bank.example", TlsLevel::Verify),
        (vec![subdomains.clone()], "A.B.bank.example.", TlsLevel::Verify),
        (vec![subdomains.clone()], "bank.example", TlsLevel::May),
        (vec![subdomains.clone()], "notbank.example", TlsLevel::May),
        (vec![subdomains.clone(), exact.clone()], "bank.example", TlsLevel::Encrypt),
        (vec![subdomains.clone(), exact], "mail.bank.example", TlsLevel::Verify),
        (vec![subdomains.clone(), deeper.clone()], "a.test.bank.example", TlsLevel::None),
        (vec![deeper, subdomains.clone()], "a.test.bank.example", TlsLevel::None),
        (vec![anything.clone(), subdomains.clone()], "mail.bank.example", TlsLevel::Verify),
        (vec![anything, subdomains], "elsewhere.example", TlsLevel::Encrypt),
    ];
    for (policies, domain, expected) in cases {
        table.update(&policies);
        assert_eq!(table.preferences_for(domain).level, expected, "{domain} {policies:?}");
    }
}

#[tokio::test]
async fn a_relay_that_must_encrypt_takes_any_certificate_and_one_that_must_be_verified_does_not() {
    let options = RigOptions { has_direct_route: false, remote: OFFERS_TLS, ..often_refreshed() };
    let rig = Rig::start(options).await;
    let verified = relay("verified", rig.remote.mx_port(), "verify", "dest.example");
    save_route(&rig, &verified).await;
    let refused = rig.send_to(&["a@dest.example"]).await;
    rig.event(refused, MessageEventType::Deferred).await;
    assert!(rig.remote.messages().is_empty());

    save_route(&rig, &RelayRoute { tls_mode: "required".to_owned(), ..verified }).await;
    let delivered = rig.deliver_to(&["b@dest.example"]).await;
    assert!(rig.remote.only_message().is_encrypted);
    assert!(delivered.tls.expect("the details of the session").used);
}

#[tokio::test]
async fn a_policy_raised_to_verify_is_not_met_by_an_idle_connection_that_was_never_verified() {
    let rig = Rig::start(RigOptions { remote: OFFERS_TLS, ..often_refreshed() }).await;
    let encrypt = policy("dest.example", TlsPolicyLevel::Encrypt);
    save_policy(&rig, &encrypt).await;
    rig.deliver_to(&["a@dest.example"]).await;
    assert!(rig.remote.only_message().is_encrypted);
    eventually("a connection is idle", async || rig.services.pool.idle_connections() == 1).await;

    save_policy(&rig, &TlsPolicy { level: TlsPolicyLevel::Verify, ..encrypt }).await;
    let refused = rig.send_to(&["b@dest.example"]).await;
    rig.event(refused, MessageEventType::Deferred).await;
    assert_eq!(rig.remote.messages().len(), 1);
}

#[tokio::test]
async fn a_relay_gets_the_current_password_and_no_connection_that_used_an_older_one() {
    let rig = Rig::start(RigOptions { has_direct_route: false, ..often_refreshed() }).await;
    let route = relay("authed", rig.remote.relay_port(), "required", "dest.example");
    for (number, password) in ["s3cret-one", "s3cret-two"].into_iter().enumerate() {
        rig.remote.accept_password(password);
        save_route(&rig, &with_password(&route, password)).await;
        let delivered = rig.deliver_to(&[&format!("rcpt{number}@dest.example")]).await;
        assert_eq!(delivered.route.as_deref(), Some("authed"));
        assert_eq!(rig.remote.messages().len(), number + 1);
        assert!(rig.remote.messages()[number].is_encrypted);
        eventually("a connection is idle", async || rig.services.pool.idle_connections() == number + 1).await;
    }

    save_route(&rig, &with_password(&route, "wrong")).await;
    let refused = rig.send_to(&[RECIPIENT]).await;
    rig.event(refused, MessageEventType::Deferred).await;
    assert_eq!(rig.remote.messages().len(), 2);
}

#[tokio::test]
async fn mail_for_a_relay_whose_password_cannot_be_read_is_held() {
    let log = Arc::new(RecordedLog::default());
    let options = RigOptions {
        has_direct_route: false,
        secrets: Arc::new(RepairableSecrets::default()),
        log: log.clone(),
        ..often_refreshed()
    };
    let rig = Rig::start(options).await;
    let route = relay("authed", rig.remote.relay_port(), "required", "dest.example");
    save_route(&rig, &with_password(&route, "s3cret-one")).await;
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.until_held().await;
    assert_eq!(rig.remote.connections(), 0);
    assert!(!rig.has_event(message_id, MessageEventType::Deferred).await);
    assert!(rig.claimable_in(4 * MINUTE).await.is_empty());
    let held = rig.claimable_in(6 * MINUTE).await;
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].last_error.as_deref(), Some("held: the password of relay authed cannot be read"));
    let errors = log.at(LogLevel::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].message.contains("authed") && errors[0].error.is_some());
}
