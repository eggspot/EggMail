use std::slice;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_storage::StorageError;
use eggmail_storage::records::{
    AcmeAccount, AcmeRenewal, ApiKey, DkimKey, Domain, DomainRemoval, DomainStatus, EncryptionKey, ObjectEncryptionKey,
    RelayRoute, Setting, SmtpCredential, StoredCertificate, Suppression, SuppressionReason, SwitchRole, SwitchStage,
    SwitchState, Tenant, TlsPolicy, TlsPolicyLevel, VerpKey, WebhookEndpoint,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::harness::{DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, only, together};

const SECOND: Duration = Duration::from_secs(1);

pub(crate) fn tenant(id: Uuid, name: &str) -> Tenant {
    Tenant {
        id,
        name: name.to_owned(),
        slug: name.to_lowercase(),
        enabled: true,
        created_at: START,
        store_attachments: false,
        external_id: None,
        quota_bytes: None,
        policy_json: None,
        sending_address_id: None,
    }
}

pub(crate) fn domain(name: &str, tenant_id: Uuid) -> Domain {
    Domain {
        id: ids::new_id(),
        tenant_id,
        name: name.to_owned(),
        status: DomainStatus::Pending,
        return_path_host: Some(format!("bounce.{name}")),
        return_path_verified: false,
        created_at: START,
        last_checked_at: None,
        next_check_at: None,
        consecutive_failures: 0,
        temporary_failure_since: None,
        sending_paused: false,
        last_error: None,
    }
}

pub(crate) async fn add_domain(store: &TestStore, name: &str, tenant_id: Uuid) -> Domain {
    let domain = domain(name, tenant_id);
    store.config.upsert_domain(&domain).await.expect("the domain is saved");
    domain
}

fn assert_conflict<T: std::fmt::Debug>(result: Result<T, StorageError>) {
    let error = result.expect_err("the change conflicts");
    assert!(error.is_conflict(), "{error:?}");
}

pub(crate) fn dkim_key(domain_id: Uuid, selector: &str, active: bool, created_at: OffsetDateTime) -> DkimKey {
    DkimKey {
        id: ids::new_id(),
        domain_id,
        selector: selector.to_owned(),
        private_key_protected: vec![9, 9, 9],
        public_key_base64: "PUBKEY".to_owned(),
        created_at,
        active,
        retired_at: None,
    }
}

async fn dkim_keys(store: &TestStore, domain_id: Uuid) -> Vec<DkimKey> {
    store.config.dkim_keys(domain_id).await.expect("the keys are readable")
}

pub(crate) fn object_key(key_id: i64) -> ObjectEncryptionKey {
    ObjectEncryptionKey { key_id, key_protected: vec![9, key_id as u8], created_at: START }
}

pub(crate) fn verp_key(key_id: u8, retired_at: Option<OffsetDateTime>) -> VerpKey {
    VerpKey { key_id, key_protected: vec![key_id; 2], created_at: START, activates_at: START - DAY, retired_at }
}

async fn verp_keys(store: &TestStore) -> Vec<VerpKey> {
    store.config.verp_keys().await.expect("the keys are readable")
}

pub(crate) fn suppression(tenant_id: Uuid, address: &str) -> Suppression {
    Suppression {
        tenant_id,
        address: address.to_owned(),
        reason: SuppressionReason::Manual,
        source: None,
        created_at: START,
        message_id: None,
    }
}

pub(crate) fn policy(pattern: &str, level: TlsPolicyLevel) -> TlsPolicy {
    TlsPolicy { id: ids::new_id(), domain_pattern: pattern.to_owned(), level }
}

pub(crate) fn route(name: &str, priority: i64) -> RelayRoute {
    RelayRoute {
        id: ids::new_id(),
        name: name.to_owned(),
        host: "smtp.example".to_owned(),
        port: 587,
        tls_mode: "verify".to_owned(),
        user_name: Some("user".to_owned()),
        password_protected: Some(vec![9, 9]),
        priority,
        enabled: true,
        domains: vec!["a.example".to_owned(), "b.example".to_owned()],
        sending_domains: vec!["c.example".to_owned()],
    }
}

pub(crate) fn certificate(name: &str) -> StoredCertificate {
    StoredCertificate {
        id: ids::new_id(),
        name: name.to_owned(),
        subjects: vec!["mail.example.com".to_owned(), "*.example.com".to_owned()],
        not_before: START - DAY,
        not_after: START + 60 * DAY,
        chain_pem: "chain".to_owned(),
        private_key_protected: vec![4, 2],
        source: "acme".to_owned(),
        thumbprint: "AB:CD".to_owned(),
        active: true,
        version: 0,
        created_at: START,
    }
}

pub(crate) fn renewal(name: &str) -> AcmeRenewal {
    AcmeRenewal {
        certificate_name: name.to_owned(),
        status: "failed".to_owned(),
        last_attempt_at: Some(START),
        next_attempt_at: Some(START + 40 * MINUTE),
        failures: 3,
        last_error: Some("dns timeout".to_owned()),
        challenge_state_json: Some(r#"{"token":1}"#.to_owned()),
        advice_json: Some(r#"{"ari":1}"#.to_owned()),
    }
}

pub(crate) fn api_key() -> ApiKey {
    ApiKey {
        id: ids::new_id(),
        tenant_id: TENANT_A,
        name: "ci".to_owned(),
        prefix: "eg_abc".to_owned(),
        key_hash: vec![1; 32],
        scopes: "send,read".to_owned(),
        created_at: START,
        last_used_at: None,
        revoked_at: None,
    }
}

pub(crate) fn smtp_credential() -> SmtpCredential {
    SmtpCredential {
        id: ids::new_id(),
        tenant_id: TENANT_A,
        user_name: "mailer".to_owned(),
        password_hash: "$hash".to_owned(),
        enabled: true,
        created_at: START,
    }
}

pub(crate) fn acme_account(directory_url: &str) -> AcmeAccount {
    AcmeAccount {
        id: ids::new_id(),
        directory_url: directory_url.to_owned(),
        email: "ops@example.com".to_owned(),
        account_key_protected: vec![1, 1],
        account_url: None,
        created_at: START,
    }
}

async fn renewals(store: &TestStore) -> Vec<AcmeRenewal> {
    store.config.acme_renewals().await.expect("the renewals are readable")
}

on_every_store! {
    async fn tenants_are_found_by_id_slug_and_external_id(store) {
        let config = &store.config;
        let saved = Tenant {
            slug: "Acme-Corp".to_owned(),
            external_id: Some("customer-1".to_owned()),
            ..tenant(ids::new_id(), "Acme Corp")
        };
        config.upsert_tenant(&saved).await.expect("the tenant is saved");
        let expected = Some(Tenant { slug: "acme-corp".to_owned(), ..saved.clone() });
        assert_eq!(config.tenant(saved.id).await.expect("readable"), expected);
        assert_eq!(config.tenant_by_slug("ACME-corp").await.expect("readable"), expected);
        assert_eq!(config.tenant_by_external_id("customer-1").await.expect("readable"), expected);
        assert_eq!(config.tenant(ids::new_id()).await.expect("readable"), None);
        assert_eq!(config.tenant_by_slug("nope").await.expect("readable"), None);
        assert_eq!(config.tenant_by_external_id("customer-2").await.expect("readable"), None);
    }

    async fn a_saved_tenant_replaces_the_stored_one_and_slugs_are_unique(store) {
        let config = &store.config;
        let bravo = tenant(ids::new_id(), "Bravo");
        let alpha = tenant(ids::new_id(), "Alpha");
        let changed = Tenant { enabled: false, store_attachments: true, quota_bytes: Some(1 << 40), ..bravo.clone() };
        for tenant in [&bravo, &alpha, &changed] {
            config.upsert_tenant(tenant).await.expect("the tenant is saved");
        }

        let twin = Tenant { slug: "ALPHA".to_owned(), ..tenant(ids::new_id(), "Twin") };
        assert_conflict(config.upsert_tenant(&twin).await);
        assert_eq!(config.tenants().await.expect("readable"), [alpha.clone(), changed.clone()]);
        let in_order_of_id = if alpha.id < changed.id { [alpha, changed] } else { [changed, alpha] };
        assert_eq!(config.tenants_after(Uuid::nil(), 10).await.expect("readable"), in_order_of_id);
        let next = config.tenants_after(in_order_of_id[0].id, 1).await.expect("readable");
        assert_eq!(next, in_order_of_id[1..]);
    }

    async fn api_keys_are_found_by_hash_touched_and_revoked_once(store) {
        let config = &store.config;
        let key = api_key();
        config.add_api_key(&key).await.expect("the key is saved");
        assert_conflict(config.add_api_key(&ApiKey { id: ids::new_id(), ..key.clone() }).await);
        assert_eq!(config.find_api_key(&[2; 32]).await.expect("readable"), None);
        assert_eq!(config.api_keys(TENANT_A).await.expect("readable"), slice::from_ref(&key));
        assert!(config.api_keys(TENANT_B).await.expect("readable").is_empty());
        config.touch_api_key(key.id, START + 3 * MINUTE).await.expect("the key is touched");
        let revoke = async |tenant_id, minutes: u32| {
            config.revoke_api_key(tenant_id, key.id, START + minutes * MINUTE).await.expect("the change is answered")
        };
        assert!(!revoke(TENANT_B, 4).await);
        assert!(revoke(TENANT_A, 5).await);
        assert!(!revoke(TENANT_A, 6).await);
        let expected = ApiKey {
            last_used_at: Some(START + 3 * MINUTE),
            revoked_at: Some(START + 5 * MINUTE),
            ..key.clone()
        };
        assert_eq!(config.find_api_key(&key.key_hash).await.expect("readable"), Some(expected));
    }

    async fn smtp_credentials_belong_to_one_tenant(store) {
        let config = &store.config;
        let credential = smtp_credential();
        config.upsert_smtp_credential(&credential).await.expect("the credential is saved");
        assert_eq!(config.find_smtp_credential("mailer").await.expect("readable"), Some(credential.clone()));
        assert_eq!(config.find_smtp_credential("Mailer").await.expect("readable"), None);
        let twin = SmtpCredential { id: ids::new_id(), tenant_id: TENANT_B, ..credential.clone() };
        assert_conflict(config.upsert_smtp_credential(&twin).await);
        let disabled = SmtpCredential { enabled: false, ..credential.clone() };
        config.upsert_smtp_credential(&disabled).await.expect("the credential is saved");
        assert_eq!(config.smtp_credentials(TENANT_A).await.expect("readable"), [disabled]);
        for (tenant_id, expected) in [(TENANT_B, false), (TENANT_A, true), (TENANT_A, false)] {
            let deleted = config.delete_smtp_credential(tenant_id, credential.id).await;
            assert_eq!(deleted.expect("the change is answered"), expected);
        }

        assert_eq!(config.find_smtp_credential("mailer").await.expect("readable"), None);
    }

    async fn domain_names_are_normalized_and_unique(store) {
        let config = &store.config;
        let saved = add_domain(&store, "Example.COM.", TENANT_A).await;
        let expected = Domain { name: "example.com".to_owned(), ..saved.clone() };
        assert_eq!(config.find_domain("EXAMPLE.com").await.expect("readable"), Some(expected.clone()));
        let verified = Domain {
            status: DomainStatus::Verified,
            return_path_verified: true,
            consecutive_failures: 2,
            last_error: Some("dns".to_owned()),
            ..expected
        };
        config.upsert_domain(&verified).await.expect("the domain is saved");
        assert_eq!(config.domain(saved.id).await.expect("readable"), Some(verified));
        assert_conflict(config.upsert_domain(&domain("example.com", TENANT_B)).await);
    }

    async fn domains_are_listed_per_tenant_and_by_due_check(store) {
        let config = &store.config;
        for (name, tenant_id, next_check_at) in [
            ("b.example", TENANT_A, None),
            ("a.example", TENANT_A, Some(START + HOUR)),
            ("c.example", TENANT_B, Some(START - MINUTE)),
            ("d.example", TENANT_B, Some(START - 10 * MINUTE)),
            ("e.example", TENANT_B, Some(START)),
        ] {
            let domain = Domain { next_check_at, ..domain(name, tenant_id) };
            config.upsert_domain(&domain).await.expect("the domain is saved");
        }

        let names = |domains: Result<Vec<Domain>, StorageError>| -> Vec<String> {
            domains.expect("the domains are readable").into_iter().map(|domain| domain.name).collect()
        };
        let all = ["a.example", "b.example", "c.example", "d.example", "e.example"];
        assert_eq!(names(config.domains(None).await), all);
        assert_eq!(names(config.domains(Some(TENANT_A)).await), all[..2]);
        assert_eq!(names(config.domains_due_for_check(START, 10).await), ["d.example", "c.example", "e.example"]);
        assert_eq!(names(config.domains_due_for_check(START, 2).await), ["d.example", "c.example"]);
    }

    async fn one_dkim_key_of_a_domain_is_active(store) {
        let id = add_domain(&store, "dkim.example", TENANT_A).await.id;
        let first = dkim_key(id, "s1", true, START);
        let second = dkim_key(id, "s2", false, START + MINUTE);
        for key in [&first, &second] {
            store.config.add_dkim_key(key).await.expect("the key is saved");
        }

        assert_eq!(dkim_keys(&store, id).await, [first.clone(), second.clone()]);
        for (activated, hours, expected) in [
            (second.id, 1, [(false, Some(START + HOUR)), (true, None)]),
            (first.id, 2, [(true, None), (false, Some(START + 2 * HOUR))]),
        ] {
            let at = START + hours * HOUR;
            store.config.set_active_dkim_key(id, activated, at).await.expect("the key is activated");
            let keys = dkim_keys(&store, id).await;
            let states: Vec<_> = keys.iter().map(|key| (key.active, key.retired_at)).collect();
            assert_eq!(states, expected);
        }

        store.config.set_active_dkim_key(id, ids::new_id(), START).await.expect_err("the key is unknown");
        assert!(dkim_keys(&store, id).await[0].active);
    }

    async fn only_a_dkim_key_that_never_signed_can_be_deleted(store) {
        let id = add_domain(&store, "cancel.example", TENANT_A).await.id;
        let [signing, pending, next] = [("s1", true), ("s2", false), ("s3", false)]
            .map(|(selector, active)| dkim_key(id, selector, active, START));
        for key in [&signing, &pending, &next] {
            store.config.add_dkim_key(key).await.expect("the key is saved");
        }

        let delete = async |domain_id, key_id| {
            store.config.delete_pending_dkim_key(domain_id, key_id).await.expect("the change is answered")
        };
        assert!(!delete(id, signing.id).await);
        assert!(!delete(ids::new_id(), pending.id).await);
        assert!(delete(id, pending.id).await);
        assert!(!delete(id, pending.id).await);
        store.config.set_active_dkim_key(id, next.id, START + HOUR).await.expect("the key is activated");
        assert!(!delete(id, signing.id).await);
        assert_eq!(dkim_keys(&store, id).await.len(), 2);
    }

    async fn a_deleted_domain_takes_its_keys_with_it(store) {
        let id = add_domain(&store, "gone.example", TENANT_A).await.id;
        store.config.add_dkim_key(&dkim_key(id, "s", true, START)).await.expect("the key is saved");
        let removal = store.config.delete_domain(id, false).await.expect("the domain is deleted");
        assert_eq!(removal, DomainRemoval::Removed);
        assert_eq!(store.config.domain(id).await.expect("readable"), None);
        assert!(dkim_keys(&store, id).await.is_empty());
    }

    async fn bounce_keys_are_added_together_and_retired_once(store) {
        let config = &store.config;
        let [first, second] = [verp_key(1, Some(START)), verp_key(2, None)];
        config.add_verp_keys(&[second.clone(), first.clone()]).await.expect("the keys are saved");
        assert_eq!(verp_keys(&store).await, [first.clone(), second.clone()]);
        assert_conflict(config.add_verp_keys(&[verp_key(3, None), verp_key(2, None)]).await);
        assert_eq!(verp_keys(&store).await, [first.clone(), second.clone()]);
        for (key_id, hours, expected) in [(2, 1, true), (2, 2, false), (1, 2, false), (7, 2, false)] {
            let retired = config.retire_verp_key(key_id, START + hours * HOUR).await;
            assert_eq!(retired.expect("the change is answered"), expected, "{key_id}");
        }

        for expected in [true, false] {
            assert_eq!(config.delete_verp_key(1).await.expect("the change is answered"), expected);
        }

        let retired = VerpKey { retired_at: Some(START + HOUR), ..second };
        assert_eq!(verp_keys(&store).await, slice::from_ref(&retired));
        config.add_verp_keys(slice::from_ref(&first)).await.expect("a deleted id is free");
        assert_eq!(verp_keys(&store).await, [first, retired]);
    }

    async fn suppressions_belong_to_one_tenant_and_ignore_case(store) {
        let config = &store.config;
        config.add_suppression(&suppression(TENANT_A, "Bounce@Example.ORG")).await.expect("saved");
        for (tenant_id, address, expected) in [
            (TENANT_A, "bounce@example.org", true),
            (TENANT_A, "BOUNCE@EXAMPLE.ORG", true),
            (TENANT_A, "other@example.org", false),
            (TENANT_B, "bounce@example.org", false),
        ] {
            assert_eq!(config.is_suppressed(tenant_id, address).await.expect("readable"), expected, "{address}");
        }

        for (tenant_id, expected) in [(TENANT_B, false), (TENANT_A, true), (TENANT_A, false)] {
            let removed = config.remove_suppression(tenant_id, "BOUNCE@example.org").await;
            assert_eq!(removed.expect("the change is answered"), expected);
        }
    }

    async fn a_repeated_suppression_keeps_the_latest_values(store) {
        store.config.add_suppression(&suppression(TENANT_A, "x@example.org")).await.expect("saved");
        let latest = Suppression {
            reason: SuppressionReason::Unsubscribe,
            source: Some("second".to_owned()),
            created_at: START + MINUTE,
            ..suppression(TENANT_A, "X@example.org")
        };
        store.config.add_suppression(&latest).await.expect("saved");
        let stored = only(store.config.suppressions(TENANT_A, None, 10).await.expect("readable").items);
        assert_eq!(stored, Suppression { address: "x@example.org".to_owned(), ..latest });
    }

    async fn suppressions_are_paged_in_address_order(store) {
        let addresses: Vec<String> = (0..7).map(|number| format!("user{number}@example.org")).collect();
        for address in &addresses {
            store.config.add_suppression(&suppression(TENANT_A, address)).await.expect("saved");
        }

        store.config.add_suppression(&suppression(TENANT_B, "other@example.org")).await.expect("saved");
        let mut seen = Vec::new();
        let mut cursor: Option<String> = None;
        for has_more in [true, true, false] {
            let page = store.config.suppressions(TENANT_A, cursor.as_deref(), 3).await.expect("readable");
            seen.extend(page.items.into_iter().map(|suppression| suppression.address));
            assert_eq!(page.next_cursor.is_some(), has_more);
            cursor = page.next_cursor;
        }

        assert_eq!(seen, addresses);
    }

    async fn a_webhook_endpoint_is_disabled_once_and_deleted_by_its_tenant(store) {
        let config = &store.config;
        let saved = store.endpoint(TENANT_A, &["message.delivered", "message.bounced"]);
        config.upsert_webhook_endpoint(&saved).await.expect("saved");
        assert_eq!(config.webhook_endpoint(saved.id).await.expect("readable"), Some(saved.clone()));
        let edited = WebhookEndpoint {
            url: "https://hooks.example.com/y".to_owned(),
            failing_since: Some(START),
            ..saved.clone()
        };
        config.upsert_webhook_endpoint(&edited).await.expect("saved");
        assert_eq!(config.webhook_endpoints(Some(TENANT_A)).await.expect("readable"), slice::from_ref(&edited));
        assert!(config.webhook_endpoints(Some(TENANT_B)).await.expect("readable").is_empty());
        for (id, reason, minutes, expected) in [
            (saved.id, "410 Gone", 1, true),
            (saved.id, "failing for 5 days", 6, false),
            (ids::new_id(), "unknown", 1, false),
        ] {
            let disabled = config.disable_webhook_endpoint(id, reason, START + minutes * MINUTE).await;
            assert_eq!(disabled.expect("the change is answered"), expected, "{reason}");
        }

        let expected = WebhookEndpoint {
            enabled: false,
            disabled_reason: Some("410 Gone".to_owned()),
            disabled_at: Some(START + MINUTE),
            ..edited
        };
        assert_eq!(config.webhook_endpoint(saved.id).await.expect("readable"), Some(expected));
        for (tenant_id, expected) in [(TENANT_B, false), (TENANT_A, true)] {
            let deleted = config.delete_webhook_endpoint(tenant_id, saved.id).await;
            assert_eq!(deleted.expect("the change is answered"), expected);
        }

        assert_eq!(config.webhook_endpoint(saved.id).await.expect("readable"), None);
    }

    async fn settings_are_global_or_of_one_tenant(store) {
        let setting = |key: &str, tenant_id, value: &str, minutes: u32| Setting {
            key: key.to_owned(),
            tenant_id,
            value_json: value.to_owned(),
            updated_at: START + minutes * MINUTE,
        };
        let of_tenant = setting("limits", Some(TENANT_A), r#"{"max":2}"#, 0);
        let latest = setting("limits", None, r#"{"max":3}"#, 1);
        let brand = setting("brand", None, r#""x""#, 0);
        for saved in [&setting("limits", None, r#"{"max":1}"#, 0), &of_tenant, &latest, &brand] {
            store.config.set_setting(saved).await.expect("the setting is saved");
        }

        for (tenant_id, expected) in
            [(None, vec![brand, latest]), (Some(TENANT_A), vec![of_tenant]), (Some(TENANT_B), vec![])]
        {
            assert_eq!(store.config.settings(tenant_id).await.expect("readable"), expected);
        }
    }

    async fn tls_policies_have_one_row_per_pattern(store) {
        let config = &store.config;
        let bank = policy("*.Bank.example", TlsPolicyLevel::Verify);
        let plain = policy("plain.example", TlsPolicyLevel::None);
        let changed = TlsPolicy { level: TlsPolicyLevel::Encrypt, ..bank.clone() };
        for saved in [&bank, &plain, &changed] {
            config.upsert_tls_policy(saved).await.expect("the policy is saved");
        }

        assert_conflict(config.upsert_tls_policy(&policy("PLAIN.example", TlsPolicyLevel::May)).await);
        let renamed = TlsPolicy { domain_pattern: "plain.example".to_owned(), ..bank.clone() };
        assert_conflict(config.upsert_tls_policy(&renamed).await);
        let expected = TlsPolicy { domain_pattern: "*.bank.example".to_owned(), ..changed };
        assert_eq!(config.tls_policies().await.expect("readable"), [expected, plain.clone()]);
        let moved = TlsPolicy { domain_pattern: "*.c.example".to_owned(), ..bank };
        config.upsert_tls_policy(&moved).await.expect("a free pattern is taken");
        assert_eq!(config.tls_policies().await.expect("readable"), [moved.clone(), plain.clone()]);
        for (id, expected) in [(moved.id, true), (ids::new_id(), false)] {
            assert_eq!(config.delete_tls_policy(id).await.expect("the change is answered"), expected);
        }

        assert_eq!(config.tls_policies().await.expect("readable"), [plain]);
    }

    async fn relay_routes_are_listed_by_priority_and_replaced_by_id(store) {
        let config = &store.config;
        let backup = route("backup", 20);
        let primary = RelayRoute { user_name: None, password_protected: None, domains: vec![], ..route("primary", 10) };
        for saved in [&backup, &primary] {
            config.upsert_relay_route(saved).await.expect("the route is saved");
        }

        assert_eq!(config.relay_routes().await.expect("readable"), [primary.clone(), backup.clone()]);
        let changed = RelayRoute {
            port: 465,
            tls_mode: "implicit".to_owned(),
            user_name: None,
            password_protected: None,
            priority: 1,
            enabled: false,
            domains: vec!["*.b.example".to_owned()],
            ..backup
        };
        config.upsert_relay_route(&changed).await.expect("the route is saved");
        assert_eq!(config.relay_routes().await.expect("readable"), [changed.clone(), primary.clone()]);
        for (id, expected) in [(primary.id, true), (ids::new_id(), false)] {
            assert_eq!(config.delete_relay_route(id).await.expect("the change is answered"), expected);
        }

        assert_eq!(config.relay_routes().await.expect("readable"), [changed]);
    }

    async fn every_certificate_change_raises_the_version(store) {
        let config = &store.config;
        let version = async || config.certificate_version().await.expect("readable");
        assert_eq!(version().await, 0);
        let web = certificate("web");
        let renewed = StoredCertificate { thumbprint: "EF:01".to_owned(), ..web.clone() };
        let smtp = certificate("smtp");
        let mut last = 0;
        for saved in [&web, &smtp, &renewed] {
            config.upsert_certificate(saved).await.expect("the certificate is saved");
            assert!(version().await > last);
            last = version().await;
        }

        assert_conflict(config.upsert_certificate(&certificate("web")).await);
        let stored = config.certificates().await.expect("readable");
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].name, "smtp");
        assert_eq!(stored[1], StoredCertificate { version: last, ..renewed });
    }

    async fn an_acme_account_is_found_by_its_directory(store) {
        let directory = "https://acme.example/directory";
        assert_eq!(store.config.acme_account(directory).await.expect("readable"), None);
        let account = acme_account(directory);
        let registered =
            AcmeAccount { account_url: Some("https://acme.example/acct/2".to_owned()), ..account.clone() };
        for saved in [account, registered] {
            store.config.upsert_acme_account(&saved).await.expect("the account is saved");
            assert_eq!(store.config.acme_account(directory).await.expect("readable"), Some(saved));
        }
    }

    async fn advice_and_challenge_state_change_nothing_else_of_a_renewal(store) {
        let config = &store.config;
        let web = renewal("web");
        config.upsert_acme_renewal(&web).await.expect("the renewal is saved");
        for json in [Some(r#"{"new":2}"#), None] {
            let text = json.map(str::to_owned);
            config.set_acme_advice("web", json).await.expect("the advice is saved");
            assert_eq!(renewals(&store).await, [AcmeRenewal { advice_json: text.clone(), ..web.clone() }]);
            config.upsert_acme_renewal(&web).await.expect("the renewal is saved");
            config.set_acme_challenge_state("web", json).await.expect("the state is saved");
            assert_eq!(renewals(&store).await, [AcmeRenewal { challenge_state_json: text, ..web.clone() }]);
            config.upsert_acme_renewal(&web).await.expect("the renewal is saved");
        }

        config.set_acme_advice("advised", Some("{}")).await.expect("the advice is saved");
        config.set_acme_challenge_state("ordered", Some("{}")).await.expect("the state is saved");
        let rows = renewals(&store).await;
        let rows: Vec<_> = rows.iter().map(|row| (row.certificate_name.as_str(), row.status.as_str())).collect();
        assert_eq!(rows, [("advised", "issued"), ("ordered", "ordering"), ("web", "failed")]);
    }

    async fn encryption_keys_are_added_once_and_rewrapped_together(store) {
        let config = &store.config;
        let key = |key_id: i64, wrapped_by: &str| EncryptionKey {
            key_id,
            wrapped_key: vec![key_id as u8; 40],
            wrapped_by: wrapped_by.to_owned(),
            created_at: START,
        };
        for saved in [key(1, "certificate:a"), key(2, "certificate:a")] {
            config.add_encryption_key(&saved).await.expect("the key is saved");
        }

        assert_conflict(config.add_encryption_key(&key(2, "certificate:b")).await);
        let rewrapped = [key(1, "certificate:b"), key(2, "certificate:b")];
        config.rewrap_encryption_keys(&rewrapped).await.expect("the keys are rewrapped");
        assert_eq!(config.encryption_keys().await.expect("readable"), rewrapped);
    }

    async fn object_encryption_keys_are_added_once_and_read_oldest_first(store) {
        let config = &store.config;
        for saved in [object_key(2), object_key(1)] {
            config.add_object_encryption_key(&saved).await.expect("the key is saved");
        }

        assert_conflict(config.add_object_encryption_key(&object_key(2)).await);
        let keys = config.object_encryption_keys().await.expect("readable");
        assert_eq!(keys, [object_key(1), object_key(2)]);
    }

    async fn a_lease_has_one_holder_until_it_expires(store) {
        let config = &store.config;
        let acquire = async |owner: &str, now| {
            config.acquire_lease("renewal", owner, MINUTE, now).await.expect("the lease is answered")
        };
        let first = acquire("node-a", START).await.expect("the lease is free");
        assert_eq!((first.owner.as_str(), first.lease_until), ("node-a", START + MINUTE));
        assert_eq!(acquire("node-b", START + 30 * SECOND).await, None);
        let again = acquire("node-a", START + 30 * SECOND).await.expect("the holder keeps it");
        assert_eq!(again.fencing_token, first.fencing_token);
        let later = START + 5 * MINUTE;
        let second = acquire("node-b", later).await.expect("the lease expired");
        assert!(second.fencing_token > first.fencing_token);
        let later_token = second.fencing_token + 1;
        let of_the_future = eggmail_storage::records::Lease { fencing_token: later_token, ..second.clone() };
        let unknown = eggmail_storage::records::Lease { name: "unknown".to_owned(), ..second.clone() };
        for (lease, expected) in [(&first, false), (&second, true), (&of_the_future, false), (&unknown, false)] {
            let renewed = config.renew_lease(lease, MINUTE, later).await;
            assert_eq!(renewed.expect("the lease is answered"), expected, "{lease:?}");
        }

        let other = config.acquire_lease("other", "node-a", MINUTE, later).await.expect("the lease is answered");
        assert!(other.is_some());
    }

    async fn a_released_lease_is_taken_over_with_a_higher_token(store) {
        let config = &store.config;
        let acquire = async |owner: &str| {
            config.acquire_lease("job", owner, HOUR, START).await.expect("the lease is answered")
        };
        let first = acquire("node-a").await.expect("the lease is free");
        config.release_lease("job", "node-b").await.expect("nothing is released");
        assert_eq!(acquire("node-b").await, None);
        config.release_lease("job", "node-a").await.expect("the lease is released");
        let second = acquire("node-b").await.expect("the lease is free");
        assert!(second.fencing_token > first.fencing_token);
    }

    async fn racing_for_a_lease_has_one_winner(store) {
        let owners: Vec<String> = (0..16).map(|number| format!("node-{number}")).collect();
        let acquired =
            together(owners.iter().map(|owner| store.config.acquire_lease("race", owner, HOUR, START))).await;
        let winners = acquired.into_iter().filter_map(|lease| lease.expect("the lease is answered")).count();
        assert_eq!(winners, 1);
    }

    async fn the_switch_state_is_one_replaceable_row(store) {
        assert_eq!(store.config.switch_state().await.expect("readable"), None);
        let first = SwitchState {
            switch_id: ids::new_id(),
            role: SwitchRole::Source,
            stage: SwitchStage::Draining,
            updated_at: START,
            detail: Some("exporting".to_owned()),
        };
        let second = SwitchState { stage: SwitchStage::Active, detail: None, ..first.clone() };
        for state in [first, second] {
            store.config.set_switch_state(&state).await.expect("the state is saved");
            assert_eq!(store.config.switch_state().await.expect("readable"), Some(state));
        }
    }
}
