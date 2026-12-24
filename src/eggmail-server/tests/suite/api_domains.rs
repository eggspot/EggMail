use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::ids;
use eggmail_core::secrets::{SecretProtector as _, SecretPurpose};
use eggmail_dkim::SigningKey;
use eggmail_dns::RecordType;
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::domains::verification::LOCK;
use eggmail_storage::records::{DkimKey, Domain, DomainStatus};
use eggmail_testkit::PlainSecrets;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_rig::{
    Answer, ApiRig, ApiServer, ApiSetup, Client, items_of, one_with, text_of, texts_of, with_settings,
};
use crate::stores::{DAY, HOUR, MINUTE, SECOND, TestStore, only, together};

const DOMAINS: &str = "/api/v1/domains";
const REQUIRED: [&str; 2] = ["dkim", "return_path"];
const BETWEEN_CHECKS: Duration = Duration::from_secs(31);
const SERVER: &str = "mta.egg.test";
const SENDING_ADDRESS: &str = "192.0.2.10";
const ONBOARDED: &str = "onboard.example";
const BROKEN_KEY: &str = "v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAwrong";
const LOOKED_UP: [RecordType; 5] =
    [RecordType::TXT, RecordType::CNAME, RecordType::MX, RecordType::A, RecordType::AAAA];

async fn onboarding(store: TestStore) -> (ApiRig, Client) {
    let settings = [
        ("Hostname", SERVER),
        ("Delivery:PublicSendingIp", SENDING_ADDRESS),
        ("Domains:MtaStsMode", "Testing"),
        ("Api:SpfInclude", ""),
    ];
    let rig = ApiRig::with(store, with_settings(&settings)).await;
    let key = rig.acme_key().await;
    (rig, key)
}

fn record<'a>(domain: &'a Answer, purpose: &str) -> &'a Value {
    one_with(&domain["records"], "purpose", purpose)
}

fn statuses<'a>(domain: &'a Answer, purposes: &[&str]) -> Vec<&'a str> {
    purposes.iter().map(|purpose| text_of(&record(domain, purpose)["status"])).collect()
}

fn dkim_hosts(domain: &Answer) -> Vec<&str> {
    let records = items_of(&domain["records"]).iter().filter(|record| record["purpose"] == "dkim");
    records.map(|record| text_of(&record["host"])).collect()
}

fn is_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl ApiServer {
    fn publish(&self, domain: &Answer, purposes: &[&str]) {
        for record in items_of(&domain["records"]) {
            let (host, value) = (text_of(&record["host"]), text_of(&record["value"]));
            if !purposes.contains(&text_of(&record["purpose"])) {
                continue;
            }

            match text_of(&record["type"]) {
                "CNAME" => self.dns.cname(host, value),
                "MX" => {
                    let (preference, exchange) = value.split_once(' ').expect("a preference and a host");
                    self.dns.mx(host, preference.parse().expect("a number"), exchange)
                }
                "TXT" => self.dns.txt(host, value),
                other => panic!("{other} records are not published here"),
            };
        }
    }

    fn stop_answering_for(&self, domain: &Answer) {
        for record in items_of(&domain["records"]) {
            for record_type in LOOKED_UP {
                self.dns.fail(text_of(&record["host"]), record_type);
            }
        }
    }

    async fn check_due_domains(&self) -> usize {
        self.api.verification.check_due_domains().await.expect("the domains are checked")
    }

    async fn can_lock(&self, domain_id: Uuid) -> bool {
        let lock = self.api.verification.try_lock(domain_id).await.expect("the lease is readable");
        lock.is_some()
    }
}

impl ApiRig {
    async fn stored_domain(&self, id: Uuid) -> Domain {
        self.config.domain(id).await.expect("the domains are readable").expect("the domain is stored")
    }

    async fn keys_of(&self, id: Uuid) -> Vec<DkimKey> {
        self.config.dkim_keys(id).await.expect("the keys are readable")
    }

    async fn has_findings(&self, id: Uuid) -> bool {
        !self.config.domain_record_checks(id).await.expect("the findings are readable").is_empty()
    }

    async fn checked(&self, key: &Client, domain: &Answer) -> Answer {
        self.pass(BETWEEN_CHECKS);
        key.verify(&domain.id()).await.is_ok()
    }
}

impl Client {
    async fn add_domain(&self, name: &str) -> Answer {
        self.post(DOMAINS, json!({ "name": name })).await
    }

    async fn domain(&self, id: &str) -> Answer {
        self.get(&format!("{DOMAINS}/{id}")).await
    }

    async fn delete_domain(&self, id: &str) -> Answer {
        self.delete(&format!("{DOMAINS}/{id}")).await
    }

    async fn records(&self, id: &str) -> Answer {
        self.get(&format!("{DOMAINS}/{id}/records")).await
    }

    async fn verify(&self, id: &str) -> Answer {
        self.post_nothing(&format!("{DOMAINS}/{id}/verify")).await
    }

    async fn rotate(&self, id: &str) -> Answer {
        self.post_nothing(&format!("{DOMAINS}/{id}/dkim/rotate")).await
    }

    async fn cancel_rotation(&self, id: &str) -> Answer {
        self.delete(&format!("{DOMAINS}/{id}/dkim/rotate")).await
    }

    async fn send_from(&self, domain: &str) -> Answer {
        self.send_message(json!({ "from": format!("x@{domain}") })).await
    }
}

on_both_stores! {
    async fn a_new_domain_gets_a_key_and_the_records_to_publish(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let created = key.add_domain("  Mail.Example.COM. ").await.is_created();
        let id = created.id();
        assert!(is_id(&id), "{id}");
        assert_eq!(created.header("Location"), Some(format!("{DOMAINS}/{id}").as_str()));
        for (member, expected) in [
            ("name", json!("mail.example.com")),
            ("status", json!("pending")),
            ("sendingPaused", json!(false)),
            ("readyToSend", json!(false)),
            ("lastCheckedAt", Value::Null),
            ("lastError", Value::Null),
            ("nextCheckAt", json!("2026-10-12T12:31:30.000Z")),
        ] {
            assert_eq!(created[member], expected, "{member}");
        }

        let records = items_of(&created["records"]);
        assert_eq!(texts_of(records, "purpose"), ["dkim", "dkim_ed25519", "return_path", "spf", "dmarc"]);
        assert!(texts_of(records, "note").iter().all(|note| !note.is_empty()));
        let public_key = text_of(&created["dkim"]["publicKey"]);
        let value = format!("v=DKIM1; k=rsa; p={public_key}");
        let dkim = json!({
            "type": "TXT",
            "host": "egg202610._domainkey.mail.example.com",
            "value": value,
            "ttl": 3600,
            "purpose": "dkim",
            "status": "pending",
            "found": null,
            "expected": value,
            "required": true,
            "note": records[0]["note"],
            "publishable": true,
        });
        assert_eq!(records[0], dkim);
        let essentials = |record: &Value| ["type", "host", "value", "required"].map(|member| record[member].clone());
        let return_path = [json!("CNAME"), json!("bounce.mail.example.com"), json!("bounces.egg.test"), json!(true)];
        assert_eq!((&records[1]["host"], &records[1]["required"]), (&json!("egg202610-ed._domainkey.mail.example.com"), &json!(false)));
        assert_eq!(essentials(&records[2]), return_path);
        assert_eq!(records[3]["value"], "v=spf1 include:spf.egg.test ~all");
        assert_eq!(records[4]["host"], "_dmarc.mail.example.com");
        assert_eq!((&records[3]["required"], &records[4]["required"]), (&json!(false), &json!(false)));
        assert_eq!(created["dkim"]["selector"], "egg202610");
        assert_eq!(created["dkim"]["active"], true);
    }

    async fn the_private_key_is_stored_protected(store) {
        let rig = ApiRig::new(store).await;
        let created = rig.acme_key().await.add_domain("new.example").await.is_created();
        let stored = only(rig.keys_of(created.uuid()).await);
        assert!(stored.active);
        assert_eq!(stored.retired_at, None);
        assert_eq!(created["dkim"]["publicKey"], stored.public_key_base64.as_str());

        let protected = &stored.private_key_protected;
        let private_key = PlainSecrets.unprotect(protected, SecretPurpose::DkimKey).expect("the key can be read");
        assert_ne!(&private_key, protected);
        assert!(PlainSecrets.unprotect(protected, SecretPurpose::WebhookSecret).is_err());
        let signing_key = SigningKey::from_der(&private_key).expect("a private key");
        assert_eq!(signing_key.public_key_base64().expect("a public key"), stored.public_key_base64);
        assert!(!created.text().contains(&STANDARD.encode(&private_key)));
    }

    async fn only_usable_names_are_registered(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for name in [
            "",
            "   ",
            "localhost",
            "1.2.3.4",
            "[1.2.3.4]",
            "a_b.example",
            "-bad.example",
            "bad..example",
            "has space.example",
            "user@example.com",
        ] {
            key.add_domain(name).await.is_invalid(&["name"]);
        }

        let international = key.add_domain("bücher.example").await.is_created();
        assert_eq!(international["name"], "xn--bcher-kva.example");
    }

    async fn a_name_is_registered_once_on_the_server(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        key.add_domain("dup.example").await.is_created();
        key.add_domain("DUP.example").await.is_invalid(&["name"]);
        key.add_domain("example.com").await.is_invalid(&["name"]);
        rig.key_of(&rig.globex).await.add_domain("dup.example").await.is_invalid(&["name"]);
    }

    async fn the_number_of_domains_of_a_tenant_is_limited(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:MaxDomainsPerTenant", "3")])).await;
        let key = rig.acme_key().await;
        key.add_domain("one.example").await.is_created();
        key.add_domain("two.example").await.is_created();
        key.add_domain("three.example").await.is_invalid(&["name"]);
        rig.key_of(&rig.globex).await.add_domain("three.example").await.is_created();
    }

    async fn domains_of_another_tenant_are_unknown(store) {
        let rig = ApiRig::new(store).await;
        let (key, other_key) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        let mine = key.add_domain("mine.example").await.is_created();
        let theirs = other_key.add_domain("theirs.example").await.is_created();
        let list = key.get(DOMAINS).await.is_ok();
        assert_eq!(texts_of(items_of(&list.json), "name"), ["example.com", "mine.example"]);
        assert_eq!(key.domain(&mine.id()).await.is_ok()["name"], "mine.example");

        for id in [theirs.id(), ids::compact(ids::new_id()), "not-an-id".to_owned()] {
            key.domain(&id).await.is_problem(ErrorCode::NotFound);
            key.records(&id).await.is_problem(ErrorCode::NotFound);
            key.verify(&id).await.is_problem(ErrorCode::NotFound);
            key.rotate(&id).await.is_problem(ErrorCode::NotFound);
            key.cancel_rotation(&id).await.is_problem(ErrorCode::NotFound);
            key.delete_domain(&id).await.is_problem(ErrorCode::NotFound);
        }

        assert_eq!(rig.stored_domain(theirs.uuid()).await.last_checked_at, None);
        assert_eq!(rig.keys_of(theirs.uuid()).await.len(), 1);
    }

    async fn deleting_a_domain_removes_its_keys_and_findings(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("gone.example").await.is_created();
        key.verify(&domain.id()).await.is_ok();
        assert!(rig.has_findings(domain.uuid()).await);

        key.delete_domain(&domain.id()).await.has_no_content();
        key.domain(&domain.id()).await.is_problem(ErrorCode::NotFound);
        key.delete_domain(&domain.id()).await.is_problem(ErrorCode::NotFound);
        assert!(rig.keys_of(domain.uuid()).await.is_empty());
        assert!(!rig.has_findings(domain.uuid()).await);
    }

    async fn domains_need_their_scope(store) {
        let rig = ApiRig::new(store).await;
        let domain = rig.acme_key().await.add_domain("new.example").await.is_created();
        let key = rig.key_with(&rig.acme, &[Scope::Webhooks, Scope::Send]).await;
        key.get(DOMAINS).await.is_problem(ErrorCode::Forbidden);
        key.add_domain("x.example").await.is_problem(ErrorCode::Forbidden);
        key.records(&domain.id()).await.is_problem(ErrorCode::Forbidden);
        rig.anonymous().records(&domain.id()).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_check_reports_every_record(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        let first = key.verify(&domain.id()).await.is_ok();
        assert_eq!(first["status"], "verifying");
        assert_eq!(statuses(&first, &REQUIRED), ["missing", "missing"]);
        assert!(first.string("lastError").contains("DKIM record egg202610._domainkey.new.example is missing"));
        assert_eq!(first["lastCheckedAt"], "2026-10-12T12:30:00.000Z");

        rig.server.publish(&domain, &REQUIRED);
        let second = rig.checked(&key, &domain).await;
        assert_eq!(second["status"], "verified");
        assert_eq!(statuses(&second, &["dkim", "return_path", "spf", "dmarc"]), ["ok", "ok", "missing", "missing"]);
        assert_eq!(second["lastError"], Value::Null);
        assert_eq!(second["returnPathVerified"], true);
        assert_eq!(record(&second, "dkim")["found"], record(&domain, "dkim")["value"]);
        assert_eq!(second["nextCheckAt"], "2026-10-13T12:30:31.000Z");
    }

    async fn a_value_that_is_not_a_key_is_shown_as_invalid(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        rig.server.dns.txt(text_of(&record(&domain, "dkim")["host"]), BROKEN_KEY);
        let checked = key.verify(&domain.id()).await.is_ok();
        assert_eq!(statuses(&checked, &["dkim"]), ["invalid"]);
        assert_eq!(record(&checked, "dkim")["found"], BROKEN_KEY);
        assert_eq!(checked["status"], "verifying");
    }

    async fn a_domain_can_be_checked_twice_a_minute(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        key.verify(&domain.id()).await.is_ok();
        rig.pass(10 * SECOND);
        let refused = key.verify(&domain.id()).await.is_problem(ErrorCode::RateLimited);
        assert_eq!(refused.header("Retry-After"), Some("20"));
        let other = key.add_domain("other.example").await.is_created();
        key.verify(&other.id()).await.is_ok();
        rig.pass(20 * SECOND);
        key.verify(&domain.id()).await.is_ok();
    }

    async fn due_domains_are_checked_in_the_background(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        rig.server.publish(&domain, &REQUIRED);
        assert_eq!(rig.server.check_due_domains().await, 2, "the domains of the rig are due");
        assert_eq!(rig.stored_domain(domain.uuid()).await.last_checked_at, None);
        rig.pass(91 * SECOND);
        assert_eq!(rig.server.check_due_domains().await, 1);
        let checked = key.domain(&domain.id()).await.is_ok();
        assert_eq!(checked["status"], "verified");
        assert_eq!(statuses(&checked, &["dkim"]), ["ok"]);
        assert_eq!(rig.server.check_due_domains().await, 0);
    }

    async fn an_unverified_domain_is_checked_often_at_first(store) {
        let rig = ApiRig::new(store).await;
        let domain = rig.acme_key().await.add_domain("new.example").await.is_created();
        rig.pass(91 * SECOND);
        rig.server.check_due_domains().await;
        let checked = rig.stored_domain(domain.uuid()).await;
        assert_eq!(checked.status, DomainStatus::Verifying);
        assert_eq!(checked.next_check_at, Some(rig.now() + 90 * SECOND));

        rig.pass(20 * MINUTE);
        rig.server.check_due_domains().await;
        let checked = rig.stored_domain(domain.uuid()).await;
        assert_eq!(checked.next_check_at, Some(rig.now() + 15 * MINUTE));
    }

    async fn a_verified_domain_that_breaks_keeps_sending_for_three_days(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        rig.server.publish(&domain, &REQUIRED);
        assert_eq!(key.verify(&domain.id()).await.is_ok()["status"], "verified");

        rig.server.dns.remove(text_of(&record(&domain, "dkim")["host"]));
        let once = rig.checked(&key, &domain).await;
        assert_eq!(once["status"], "verified", "one failure is confirmed first");
        assert_eq!(statuses(&once, &["dkim"]), ["missing"]);
        rig.pass(16 * MINUTE);
        let twice = key.verify(&domain.id()).await.is_ok();
        assert_eq!(twice["status"], "temporary_failure");
        assert_eq!((&twice["sendingPaused"], &twice["readyToSend"]), (&json!(false), &json!(true)));
        assert!(twice["lastError"].is_string());
        key.send_from("new.example").await.is_accepted();

        rig.pass(73 * HOUR);
        let failed = key.verify(&domain.id()).await.is_ok();
        assert_eq!(failed["status"], "failed");
        assert_eq!((&failed["sendingPaused"], &failed["readyToSend"]), (&json!(true), &json!(false)));
        key.send_from("new.example").await.is_problem(ErrorCode::DomainNotVerified);

        rig.server.publish(&domain, &["dkim"]);
        let recovered = rig.checked(&key, &domain).await;
        assert_eq!(recovered["status"], "verified");
        assert_eq!(recovered["sendingPaused"], false);
        key.send_from("new.example").await.is_accepted();
    }

    async fn a_dns_outage_changes_nothing(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        rig.server.publish(&domain, &REQUIRED);
        key.verify(&domain.id()).await.is_ok();
        rig.server.stop_answering_for(&domain);
        for _ in 0..4 {
            rig.pass(6 * MINUTE);
            let checked = key.verify(&domain.id()).await.is_ok();
            assert_eq!(checked["status"], "verified");
            assert_eq!(statuses(&checked, &["dkim", "return_path", "spf"]), ["ok", "ok", "missing"]);
        }

        let stored = rig.stored_domain(domain.uuid()).await;
        assert_eq!(stored.consecutive_failures, 0);
        assert_eq!(stored.next_check_at, Some(rig.now() + 5 * MINUTE));
    }

    async fn a_new_key_signs_once_its_record_is_found(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        let id = domain.id();
        rig.server.publish(&domain, &REQUIRED);
        key.verify(&id).await.is_ok();
        rig.pass(DAY);

        let rotated = key.rotate(&id).await.is_ok();
        let (old_host, new_host) = ("egg202610._domainkey.new.example", "egg202610-2._domainkey.new.example");
        assert_eq!(rotated["status"], "verified");
        assert_eq!(dkim_hosts(&rotated), [old_host, new_host]);
        let new_record = one_with(&rotated["records"], "host", new_host);
        assert_eq!((&new_record["required"], &new_record["status"]), (&json!(false), &json!("pending")));
        assert_eq!(one_with(&rotated["records"], "host", old_host)["required"], true);
        assert_eq!((&rotated["dkim"]["selector"], &rotated["dkim"]["active"]), (&json!("egg202610-2"), &json!(false)));
        let are_active = async || rig.keys_of(domain.uuid()).await.iter().map(|key| key.active).collect::<Vec<_>>();
        assert_eq!(are_active().await, [true, false]);

        assert_eq!(rig.checked(&key, &domain).await["status"], "verified");
        assert_eq!(are_active().await, [true, false], "the new record is not published yet");
        key.rotate(&id).await.is_problem(ErrorCode::Conflict);

        rig.server.publish(&rotated, &["dkim"]);
        let switched = rig.checked(&key, &domain).await;
        assert_eq!((&switched["dkim"]["selector"], &switched["dkim"]["active"]), (&json!("egg202610-2"), &json!(true)));
        assert_eq!(are_active().await, [false, true]);
        let retirements: Vec<_> = rig.keys_of(domain.uuid()).await.iter().map(|key| key.retired_at).collect();
        assert_eq!(retirements, [Some(rig.now()), None]);

        rig.pass(6 * DAY);
        assert_eq!(dkim_hosts(&key.domain(&id).await), [old_host, new_host]);
        rig.pass(2 * DAY);
        let later = key.domain(&id).await.is_ok();
        assert_eq!(dkim_hosts(&later), [new_host]);
        assert_eq!(items_of(&later["dkimKeys"]).len(), 2);
        rig.pass(DAY);
        assert_eq!(key.rotate(&id).await.is_ok()["dkim"]["selector"], "egg202610-3", "a selector is never reused");
    }

    async fn a_pending_rotation_can_be_cancelled(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        key.cancel_rotation(&domain.id()).await.is_problem(ErrorCode::NotFound);
        rig.pass(HOUR);
        key.rotate(&domain.id()).await.is_ok();
        let cancelled = key.cancel_rotation(&domain.id()).await.is_ok();
        assert_eq!(texts_of(items_of(&cancelled["dkimKeys"]), "selector"), ["egg202610"]);
        assert_eq!(dkim_hosts(&cancelled), ["egg202610._domainkey.new.example"]);
        assert_eq!(cancelled["dkim"]["active"], true);
        rig.pass(HOUR);
        assert_eq!(key.rotate(&domain.id()).await.is_ok()["dkim"]["selector"], "egg202610-2");
    }

    async fn rotations_at_the_same_time_create_one_key(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let domain = key.add_domain("new.example").await.is_created();
        let id = domain.id();
        let answers = together((0..4).map(|_| key.rotate(&id))).await;
        assert_eq!(answers.iter().filter(|answer| answer.status.is_success()).count(), 1);
        for refused in answers.into_iter().filter(|answer| !answer.status.is_success()) {
            refused.is_problem(ErrorCode::Conflict);
        }

        assert_eq!(rig.keys_of(domain.uuid()).await.len(), 2);
    }

    async fn findings_are_seen_by_every_replica(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let good = key.add_domain("good.example").await.is_created();
        let broken = key.add_domain("broken.example").await.is_created();
        rig.server.publish(&good, &REQUIRED);
        rig.server.dns.txt(text_of(&record(&broken, "dkim")["host"]), BROKEN_KEY);
        assert_eq!(key.verify(&good.id()).await.is_ok()["status"], "verified");
        key.verify(&broken.id()).await.is_ok();

        let replica = ApiServer::start(&rig, ApiSetup::default());
        let key = replica.anonymous().with_key(&rig.add_key(&rig.acme, &Scope::ALL).await);
        let seen = key.domain(&good.id()).await.is_ok();
        assert_eq!(statuses(&seen, &["dkim", "return_path", "spf", "dmarc"]), ["ok", "ok", "missing", "missing"]);
        assert_eq!(record(&seen, "dkim")["found"], record(&good, "dkim")["value"]);
        assert_eq!(record(&seen, "spf")["found"], Value::Null);
        let seen = key.domain(&broken.id()).await.is_ok();
        assert_eq!(statuses(&seen, &REQUIRED), ["invalid", "missing"]);
        assert_eq!(record(&seen, "dkim")["found"], BROKEN_KEY);
        assert_eq!(seen["status"], "verifying");
    }

    async fn a_domain_is_worked_on_by_one_replica_at_a_time(store) {
        let rig = ApiRig::new(store).await;
        let domain = rig.acme_key().await.add_domain("new.example").await.is_created();
        let (id, uuid) = (domain.id(), domain.uuid());
        let replica = ApiServer::start(&rig, ApiSetup::default());
        let key = replica.anonymous().with_key(&rig.add_key(&rig.acme, &Scope::ALL).await);
        rig.pass(BETWEEN_CHECKS);
        let verification = &rig.server.api.verification;
        let lock = verification.try_lock(uuid).await.expect("the lease is readable").expect("nobody has it");
        assert!(!rig.server.can_lock(uuid).await);
        assert!(!replica.can_lock(uuid).await);
        key.verify(&id).await.is_problem(ErrorCode::RateLimited);
        key.rotate(&id).await.is_problem(ErrorCode::Conflict);
        key.delete_domain(&id).await.is_problem(ErrorCode::Conflict);
        rig.pass(MINUTE);
        replica.check_due_domains().await;
        assert!(!rig.has_findings(uuid).await);

        lock.release().await;
        key.verify(&id).await.is_ok();
        key.rotate(&id).await.is_ok();
        key.delete_domain(&id).await.has_no_content();
    }

    async fn the_lock_of_a_dead_replica_expires(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.add_domain("new.example").await.is_created().id();
        let lease = format!("domain-verification:{id}");
        let taken = rig.config.acquire_lease(&lease, "a dead replica", LOCK, rig.now()).await;
        assert!(taken.expect("the lease is readable").is_some());
        rig.pass(BETWEEN_CHECKS);
        key.verify(&id).await.is_problem(ErrorCode::RateLimited);
        rig.pass(LOCK + SECOND);
        key.verify(&id).await.is_ok();
    }

    async fn a_domain_another_replica_just_checked_is_not_checked_again(store) {
        let rig = ApiRig::new(store).await;
        rig.acme_key().await.add_domain("new.example").await.is_created();
        let replica = ApiServer::start(&rig, ApiSetup::default());
        rig.pass(2 * MINUTE);
        assert!(rig.server.check_due_domains().await > 0);
        assert_eq!(replica.check_due_domains().await, 0);
    }

    async fn a_server_with_its_own_name_lists_every_record(store) {
        let (_rig, key) = onboarding(store).await;
        let domain = key.add_domain(ONBOARDED).await.is_created();
        let records = items_of(&domain["records"]);
        let purposes =
            ["dkim", "dkim_ed25519", "return_path", "spf", "dmarc", "tls_rpt", "mta_sts", "mta_sts_host", "bounce_mx", "ptr"];
        assert_eq!(texts_of(records, "purpose"), purposes);
        let with = |member: &str, value: bool| {
            let matching = records.iter().filter(|record| record[member] == value);
            matching.map(|record| text_of(&record["purpose"])).collect::<Vec<_>>()
        };
        assert_eq!(with("required", true), REQUIRED);
        assert_eq!(with("publishable", false), ["bounce_mx", "ptr"]);

        for (purpose, record_type, host, value) in [
            ("spf", "TXT", ONBOARDED, "v=spf1 ip4:192.0.2.10 ~all"),
            ("dmarc", "TXT", "_dmarc.onboard.example", "v=DMARC1; p=none; rua=mailto:dmarc@onboard.example"),
            ("tls_rpt", "TXT", "_smtp._tls.onboard.example", "v=TLSRPTv1; rua=mailto:tls-rpt@onboard.example"),
            ("mta_sts_host", "CNAME", "mta-sts.onboard.example", SERVER),
            ("bounce_mx", "MX", "bounces.egg.test", "10 mta.egg.test"),
            ("ptr", "PTR", "10.2.0.192.in-addr.arpa", SERVER),
        ] {
            let record = record(&domain, purpose);
            let found = (text_of(&record["type"]), text_of(&record["host"]), text_of(&record["value"]));
            assert_eq!(found, (record_type, host, value), "{purpose}");
        }

        let policy = record(&domain, "mta_sts");
        assert_eq!(policy["host"], "_mta-sts.onboard.example");
        let id = text_of(&policy["value"]).strip_prefix("v=STSv1; id=").expect("a policy id");
        assert!(id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit()), "{id}");
    }

    async fn the_records_come_with_a_zone_file_and_the_policy(store) {
        let (_rig, key) = onboarding(store).await;
        let id = key.add_domain(ONBOARDED).await.is_created().id();
        let records = key.records(&id).await.is_ok();
        assert_eq!((records.string("id"), records.string("name")), (id.as_str(), ONBOARDED));
        assert_eq!((&records["readyToSend"], &records["checkedAt"]), (&json!(false), &Value::Null));
        assert_eq!(items_of(&records["records"]).len(), 10);
        let zone = records.string("zoneFile");
        for line in [
            "; DNS records for onboard.example",
            "; DKIM (required):",
            "; DMARC (recommended):",
            "onboard.example. 3600 IN TXT \"v=spf1 ip4:192.0.2.10 ~all\"",
            "_dmarc.onboard.example. 3600 IN TXT \"v=DMARC1; p=none; rua=mailto:dmarc@onboard.example\"",
            "bounce.onboard.example. 3600 IN CNAME bounces.egg.test.",
            "; MX bounces.egg.test -> 10 mta.egg.test (published once by whoever runs EggMail, not in this zone)",
            "mta-sts.onboard.example. 3600 IN CNAME mta.egg.test.",
            "_smtp._tls.onboard.example. 3600 IN TXT \"v=TLSRPTv1; rua=mailto:tls-rpt@onboard.example\"",
            "; PTR 10.2.0.192.in-addr.arpa -> mta.egg.test",
        ] {
            assert!(zone.contains(line), "{line} is missing:\n{zone}");
        }

        let dkim = zone.lines().find(|line| line.contains("._domainkey.onboard.example. 3600 IN TXT"));
        let strings: Vec<_> = dkim.expect("a DKIM line").split('"').skip(1).step_by(2).collect();
        assert!(strings.len() == 2 && strings.iter().all(|text| text.len() <= 255), "{strings:?}");
        assert_eq!(strings.concat(), text_of(&record(&records, "dkim")["value"]));
        let policy = json!({
            "url": "https://mta-sts.onboard.example/.well-known/mta-sts.txt",
            "host": "mta-sts.onboard.example",
            "content": "version: STSv1\r\nmode: testing\r\nmx: mta.egg.test\r\nmax_age: 604800\r\n",
        });
        assert_eq!(records["mtaStsPolicy"], policy);

        let as_text = key.get(&format!("{DOMAINS}/{id}/records?format=zone")).await.is_ok();
        assert_eq!(as_text.header("Content-Type"), Some("text/plain; charset=utf-8"));
        assert_eq!(as_text.text(), zone);
    }

    async fn a_huge_record_is_shown_shortened(store) {
        let (rig, key) = onboarding(store).await;
        let domain = key.add_domain(ONBOARDED).await.is_created();
        let value = format!("v=DMARC1; p=none; rua=mailto:{}@x.test", "a".repeat(6000));
        rig.server.dns.txt("_dmarc.onboard.example", &value);
        let checked = rig.checked(&key, &domain).await;
        assert_eq!(statuses(&checked, &["dmarc"]), ["ok"]);
        assert_eq!(record(&checked, "dmarc")["found"], format!("{}... (truncated)", &value[..2048]));
    }

    async fn a_domain_with_every_record_is_all_right(store) {
        let (rig, key) = onboarding(store).await;
        let domain = key.add_domain(ONBOARDED).await.is_created();
        let records = items_of(&domain["records"]);
        let mut in_zones = texts_of(records, "purpose");
        in_zones.retain(|purpose| *purpose != "ptr");
        rig.server.publish(&domain, &in_zones);
        rig.server.dns.address(SERVER, SENDING_ADDRESS).ptr(SENDING_ADDRESS, SERVER);
        let checked = rig.checked(&key, &domain).await;
        assert_eq!((&checked["status"], &checked["readyToSend"]), (&json!("verified"), &json!(true)));
        assert_eq!(texts_of(items_of(&checked["records"]), "status"), ["ok"; 10]);
        assert_eq!(record(&checked, "mta_sts_host")["found"], SERVER);
        assert_eq!(record(&checked, "bounce_mx")["found"], "10 mta.egg.test");
        assert!(text_of(&record(&checked, "ptr")["found"]).contains(SERVER));

        let listed = key.records(&domain.id()).await.is_ok();
        assert_eq!((&listed["readyToSend"], &listed["records"]), (&json!(true), &checked["records"]));
        assert_eq!(listed["checkedAt"], checked["lastCheckedAt"]);
    }

    async fn advised_records_never_stop_a_domain_from_sending(store) {
        let (rig, key) = onboarding(store).await;
        let domain = key.add_domain(ONBOARDED).await.is_created();
        rig.server.publish(&domain, &REQUIRED);
        let checked = rig.checked(&key, &domain).await;
        assert_eq!(checked["readyToSend"], true);
        for purpose in ["spf", "dmarc", "tls_rpt", "mta_sts", "mta_sts_host", "bounce_mx"] {
            let record = record(&checked, purpose);
            assert_eq!((&record["status"], &record["found"]), (&json!("missing"), &Value::Null), "{purpose}");
        }

        let dns = &rig.server.dns;
        dns.address(SERVER, SENDING_ADDRESS).ptr(SENDING_ADDRESS, "ptr.elsewhere.test");
        dns.txt(ONBOARDED, "v=spf1 include:_spf.elsewhere.test ~all");
        dns.txt("_dmarc.onboard.example", "v=DMARC1; p=banana");
        dns.txt("_smtp._tls.onboard.example", "v=TLSRPTv1; rua=ftp://nope.test");
        dns.txt("_mta-sts.onboard.example", "v=STSv1; id=oldoldold");
        dns.cname("mta-sts.onboard.example", "elsewhere.test").mx("bounces.egg.test", 10, "mx.elsewhere.test");
        let checked = rig.checked(&key, &domain).await;
        for (purpose, status, found) in [
            ("spf", "mismatch", "v=spf1 include:_spf.elsewhere.test ~all"),
            ("dmarc", "invalid", "v=DMARC1; p=banana"),
            ("tls_rpt", "invalid", "v=TLSRPTv1; rua=ftp://nope.test"),
            ("mta_sts", "mismatch", "v=STSv1; id=oldoldold"),
            ("mta_sts_host", "mismatch", "elsewhere.test"),
            ("bounce_mx", "mismatch", "10 mx.elsewhere.test"),
            ("ptr", "mismatch", "ptr.elsewhere.test"),
        ] {
            let record = record(&checked, purpose);
            assert_eq!(record["status"], status, "{purpose}");
            assert!(text_of(&record["found"]).contains(found), "{purpose}: {record}");
        }

        assert_eq!((&checked["status"], &checked["readyToSend"]), (&json!("verified"), &json!(true)));
    }

    async fn a_wrong_required_record_is_named(store) {
        let (rig, key) = onboarding(store).await;
        let domain = key.add_domain(ONBOARDED).await.is_created();
        rig.server.publish(&domain, &["dkim"]);
        rig.server.dns.cname("bounce.onboard.example", "someone-else.test");
        let checked = rig.checked(&key, &domain).await;
        assert_eq!(checked["readyToSend"], false);
        let return_path = record(&checked, "return_path");
        assert_eq!((&return_path["status"], &return_path["found"]), (&json!("mismatch"), &json!("someone-else.test")));
        let problem = "Return-path record bounce.onboard.example does not have the expected value";
        assert!(checked.string("lastError").contains(problem), "{checked:?}");
    }

    async fn a_domain_that_receives_mail_lists_its_mail_exchanger(store) {
        let (rig, key) = onboarding(store).await;
        let domain = key.add_domain(ONBOARDED).await.is_created();
        let (id, name) = (domain.id(), "inbound_mx");
        let settings_path = format!("{DOMAINS}/{id}/inbound");
        let lists_it = |answer: &Answer| texts_of(items_of(&answer["records"]), "purpose").contains(&name);
        assert!(!lists_it(&domain));
        let verified = Domain { status: DomainStatus::Verified, ..rig.stored_domain(domain.uuid()).await };
        rig.save_domain(verified).await;
        key.patch(&settings_path, json!({ "enabled": true })).await.is_ok();

        let records = key.records(&id).await.is_ok();
        let expected = json!({
            "type": "MX",
            "host": ONBOARDED,
            "value": "10 mta.egg.test",
            "ttl": 3600,
            "purpose": name,
            "status": "pending",
            "found": null,
            "expected": "10 mta.egg.test",
            "required": false,
            "note": record(&records, name)["note"],
            "publishable": true,
        });
        assert_eq!(record(&records, name), &expected);
        assert_eq!(key.get(&settings_path).await.is_ok()["mx"]["status"], "pending");

        rig.server.dns.mx(ONBOARDED, 10, SERVER);
        assert_eq!(statuses(&rig.checked(&key, &domain).await, &[name]), ["ok"]);
        assert_eq!(key.get(&settings_path).await.is_ok()["mx"]["status"], "ok");
        key.patch(&settings_path, json!({ "enabled": false })).await.is_ok();
        assert!(!lists_it(&key.records(&id).await.is_ok()));
        assert_eq!(key.get(&settings_path).await.is_ok()["mx"].get("status"), None);
    }
}
