use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::tls::certificate_orders::CertificateOrders;
use eggmail_server::tls::material::{CertificateMaterial, pem_of};
use eggmail_server::tls::self_signed;
use eggmail_storage::records::StoredCertificate;
use eggmail_testkit::{CertificateRequest, IssuedCertificate, PlainSecrets};
use eggmail_tls::Certificate;
use serde_json::{Value, json};

use crate::acme_rig::{AcmeRig, HOST};
use crate::action_rig::eventually;
use crate::api_rig::{Answer, ApiRig, ApiSetup, Client, items_of, text_of, texts_of};
use crate::certificate_samples::{archive_of, certificate_for, key_pem};
use crate::renewal_rig::{CERTIFICATE_NAME, RenewalRig, settings_for};
use crate::stores::{DAY, MINUTE, TestStore, only};

const CERTIFICATES: &str = "/api/v1/admin/certificates";
const ORDERS: &str = "/api/v1/admin/certificates/acme";
const UPLOADED_HOST: &str = "mail.upload.test";
const ARCHIVE_PASSWORD: &str = "pw";

fn thumbprint_of(issued: &IssuedCertificate) -> String {
    Certificate::parse(&issued.encoded).expect("a certificate").sha256()
}

fn pem_upload(issued: &IssuedCertificate) -> Value {
    json!({ "certificatePem": pem_of(&issued.encoded), "privateKeyPem": key_pem(issued) })
}

fn archive_upload(issued: &IssuedCertificate, password: &str) -> Value {
    let archive = archive_of(&[&issued.encoded], &issued.key, ARCHIVE_PASSWORD);
    json!({ "pfxBase64": STANDARD.encode(archive), "pfxPassword": password })
}

impl ApiRig {
    async fn ordering_certificates(store: TestStore) -> (Self, AcmeRig) {
        let (acme, renewal) = {
            let rig = RenewalRig::start(&store).await;
            let renewal = rig.renewal_with(|parts| parts.settings = settings_for(&[HOST]));
            (rig.acme, renewal)
        };
        let orders = CertificateOrders::new(Some(Arc::new(renewal)), store.log.clone());
        let setup = ApiSetup { certificate_orders: Some(orders), ..ApiSetup::default() };
        (Self::with(store, setup).await, acme)
    }

    async fn stored_certificates(&self) -> Vec<StoredCertificate> {
        self.config.certificates().await.expect("the certificates are readable")
    }

    async fn certificate_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.stored_certificates().await.into_iter().map(|one| one.name).collect();
        names.sort();
        names
    }
}

impl Client {
    async fn upload(&self, body: Value) -> Answer {
        self.post(CERTIFICATES, body).await
    }

    async fn order(&self, names: &[&str]) -> Answer {
        self.post(ORDERS, json!({ "domains": names })).await
    }

    async fn order_after_the_running_one(&self, names: &[&str]) {
        eventually("the order starts", async || {
            let answer = self.order(names).await;
            if answer.status == http::StatusCode::CONFLICT {
                return false;
            }

            answer.is_accepted();
            true
        })
        .await;
    }

    async fn has_orders_issued(&self, count: usize) {
        eventually("the orders are done", async || {
            let renewals = self.get(ORDERS).await.is_ok();
            let states = texts_of(items_of(&renewals.json), "status");
            assert!(!states.contains(&"failed"), "{renewals:?}");
            states.len() == count && states.iter().all(|state| *state == "issued")
        })
        .await;
    }
}

on_both_stores! {
    async fn an_uploaded_certificate_replaces_the_self_signed_one(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let placeholder = self_signed::create(UPLOADED_HOST, &PlainSecrets, rig.now()).expect("a certificate");
        rig.config.upsert_certificate(&placeholder).await.expect("the certificate is saved");
        let other_host = format!("smtp.{UPLOADED_HOST}");
        let hosts = [UPLOADED_HOST, other_host.as_str()];
        let request = CertificateRequest::for_hosts(&hosts).with_rsa_key();
        let issued = request.valid(rig.now() - DAY, rig.now() + 90 * DAY).self_signed();

        let uploaded = admin.upload(pem_upload(&issued)).await.is_created();
        assert_eq!(uploaded.header("Location"), Some(format!("{CERTIFICATES}/{}", uploaded.id()).as_str()));
        assert_eq!((uploaded.string("source"), &uploaded["active"]), ("upload", &json!(true)));
        assert!(uploaded.string("subject").contains(&format!("CN={UPLOADED_HOST}")));
        assert_eq!(uploaded["san"], json!(hosts));
        assert_eq!(uploaded.string("thumbprint"), thumbprint_of(&issued));
        assert!(uploaded.string("notAfter").starts_with("2027-01-10T"));

        let stored = rig.stored_certificates().await;
        let of_source = |source: &str| stored.iter().find(|one| one.source == source).expect("a certificate");
        assert!(!of_source(self_signed::SOURCE).active);
        let upload = of_source("upload");
        assert!(!upload.chain_pem.contains("PRIVATE KEY"));
        let material = CertificateMaterial::of_stored(upload, &PlainSecrets).expect("the certificate is usable");
        material.certified_key().expect("the key belongs to the certificate");
        assert_eq!(material.leaf.encoded(), issued.encoded);

        let list = admin.get(CERTIFICATES).await.is_ok();
        let mut sources = texts_of(items_of(&list.json), "source");
        sources.sort_unstable();
        assert_eq!(sources, ["self_signed", "upload"]);
        assert!(!list.text().contains("PRIVATE"));
        admin.upload(pem_upload(&issued)).await.is_problem(ErrorCode::Conflict);
    }

    async fn elliptic_curve_keys_and_archives_can_be_uploaded(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let in_text = certificate_for(&["ec.upload.test"], rig.now(), 90 * DAY);
        let in_archive = certificate_for(&["pfx.upload.test"], rig.now(), 90 * DAY);
        admin.upload(pem_upload(&in_text)).await.is_created();
        let uploaded = admin.upload(archive_upload(&in_archive, ARCHIVE_PASSWORD)).await.is_created();
        assert_eq!(uploaded.string("thumbprint"), thumbprint_of(&in_archive));
        assert_eq!(uploaded["san"], json!(["pfx.upload.test"]));
        let stored = rig.stored_certificates().await;
        assert_eq!(stored.len(), 2);
        for certificate in &stored {
            let material = CertificateMaterial::of_stored(certificate, &PlainSecrets).expect("usable");
            material.certified_key().expect("the key belongs to the certificate");
        }
    }

    async fn unusable_uploads_name_the_field_and_store_nothing(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let issued = certificate_for(&[UPLOADED_HOST], rig.now(), 90 * DAY);
        let other = certificate_for(&["other.test"], rig.now(), 90 * DAY);
        let expired = certificate_for(&["expired.test"], rig.now() - 100 * DAY, 90 * DAY);
        let early = certificate_for(&["early.test"], rig.now() + 2 * DAY + 5 * MINUTE, 90 * DAY);
        let nameless = CertificateRequest::for_hosts(&[]).valid(rig.now() - DAY, rig.now() + DAY).self_signed();
        let chain = pem_of(&issued.encoded);
        let mut both = archive_upload(&issued, ARCHIVE_PASSWORD);
        both["certificatePem"] = json!(chain);
        both["privateKeyPem"] = json!(key_pem(&issued));
        let refused = [
            (json!({}), "certificatePem"),
            (json!({ "certificatePem": chain }), "privateKeyPem"),
            (json!({ "certificatePem": chain, "privateKeyPem": key_pem(&other) }), "privateKeyPem"),
            (json!({ "certificatePem": "not pem", "privateKeyPem": key_pem(&issued) }), "certificatePem"),
            (pem_upload(&expired), "certificatePem"),
            (pem_upload(&early), "certificatePem"),
            (pem_upload(&nameless), "certificatePem"),
            (archive_upload(&issued, "wrong"), "pfxBase64"),
            (json!({ "pfxBase64": STANDARD.encode("not an archive") }), "pfxBase64"),
            (both, "certificatePem"),
        ];
        for (body, field) in refused {
            admin.upload(body).await.is_invalid(&[field]);
        }

        assert!(rig.stored_certificates().await.is_empty());
    }

    async fn an_order_needs_acme_to_be_configured(store) {
        let rig = ApiRig::new(store).await;
        let refused = rig.signed_in("root").await.order(&["mx.example.com"]).await;
        assert_eq!(refused.is_problem(ErrorCode::NotReady).header("Retry-After"), Some("5"));
    }

    async fn an_order_names_public_hosts(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let many: Vec<_> = (0..11).map(|number| format!("h{number}.example.com")).collect();
        let many: Vec<_> = many.iter().map(String::as_str).collect();
        let refused: [&[&str]; 6] =
            [&[], &["not a host"], &["1.2.3.4"], &["localhost"], &["mx.example.com", "*."], &many];
        for names in refused {
            admin.order(names).await.is_invalid(&["domains"]);
        }

        admin.post(ORDERS, json!({})).await.is_invalid(&["domains"]);
    }

    async fn an_ordered_certificate_is_issued_in_the_background(store) {
        let (rig, acme) = ApiRig::ordering_certificates(store).await;
        let admin = rig.signed_in("root").await;
        let hosts = ["shop.service.example", "www.shop.service.example"];
        let pending = admin.order(&["Shop.Service.example", hosts[1], hosts[0]]).await.is_accepted();
        assert_eq!(pending.string("status"), "pending");
        admin.has_orders_issued(1).await;

        assert_eq!(acme.authority.count("newOrder"), 1);
        let certificate = only(items_of(&admin.get(CERTIFICATES).await.is_ok().json).to_vec());
        assert_eq!((&certificate["source"], &certificate["active"]), (&json!("acme"), &json!(true)));
        assert_eq!(certificate["san"], json!(hosts));
        let name = text_of(&certificate["name"]);
        assert!(name.starts_with("acme:shop.service.example+"));
        let renewal = only(items_of(&admin.get(ORDERS).await.is_ok().json).to_vec());
        assert_eq!((text_of(&renewal["certificateName"]), &renewal["failures"]), (name, &json!(0)));
        assert!(renewal["lastError"].is_null() && renewal["lastAttemptAt"].is_string());
    }

    async fn one_order_runs_at_a_time(store) {
        let (rig, acme) = ApiRig::ordering_certificates(store).await;
        let admin = rig.signed_in("root").await;
        let held = acme.authority.hold_validation();
        admin.order(&["a.service.example"]).await.is_accepted();
        admin.order(&["b.service.example"]).await.is_problem(ErrorCode::Conflict);
        held.release();
        admin.order_after_the_running_one(&["b.service.example"]).await;
        admin.has_orders_issued(2).await;
        assert_eq!(rig.certificate_names().await, ["acme:a.service.example", "acme:b.service.example"]);
    }

    async fn certificates_for_other_sets_of_names_stay_side_by_side(store) {
        let (rig, _acme) = ApiRig::ordering_certificates(store).await;
        let admin = rig.signed_in("root").await;
        admin.order(&["a.service.example", "b.service.example"]).await.is_accepted();
        admin.order_after_the_running_one(&["a.service.example", "c.service.example"]).await;
        admin.has_orders_issued(2).await;
        let stored = rig.stored_certificates().await;
        assert!(stored.iter().all(|certificate| certificate.active));
        assert_ne!(stored[0].name, stored[1].name);
    }

    async fn ordering_the_configured_names_renews_the_configured_certificate(store) {
        let (rig, _acme) = ApiRig::ordering_certificates(store).await;
        let admin = rig.signed_in("root").await;
        admin.order(&[HOST]).await.is_accepted();
        admin.has_orders_issued(1).await;
        assert_eq!(rig.certificate_names().await, [CERTIFICATE_NAME]);
    }

    async fn a_failed_order_is_recorded(store) {
        let (rig, acme) = ApiRig::ordering_certificates(store).await;
        let admin = rig.signed_in("root").await;
        acme.authority.fail("newOrder", 500, "serverInternal", "busy");
        admin.order(&["shop.service.example"]).await.is_accepted();
        eventually("the order has failed", async || {
            let renewals = admin.get(ORDERS).await.is_ok();
            items_of(&renewals.json).iter().any(|renewal| renewal["status"] == "failed")
        }).await;
        let renewal = only(items_of(&admin.get(ORDERS).await.is_ok().json).to_vec());
        assert_eq!(renewal["failures"], 1);
        assert!(renewal["lastError"].is_string() && renewal["nextAttemptAt"].is_string());
        assert!(rig.stored_certificates().await.is_empty());
    }

    async fn certificates_are_for_administrators(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        for path in [CERTIFICATES, ORDERS] {
            alice.get(path).await.is_problem(ErrorCode::Forbidden);
            alice.post(path, json!({})).await.is_problem(ErrorCode::Forbidden);
        }

        let unknown = format!("{CERTIFICATES}/{}", ids::compact(ids::new_id()));
        rig.signed_in("root").await.get(&unknown).await.is_problem(ErrorCode::NotFound);
    }
}
