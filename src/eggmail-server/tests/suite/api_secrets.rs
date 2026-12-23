use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::ids;
use eggmail_core::secrets::{SecretProtector as _, SecretPurpose};
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::secrets::key_ring::SecretKeyRing;
use eggmail_server::secrets::key_wrapping::KeyWrapper;
use eggmail_server::tls::material::pem_of;
use eggmail_testkit::CertificateRequest;
use serde_json::json;

use crate::api_rig::{ApiRig, ApiSetup, Client};
use crate::certificate_samples::key_pem;
use crate::route_index::{API, documented_routes};
use crate::stores::{DAY, TestStore, only};

const ENDLESS_ANSWER: &str = "/api/v1/mail/events";
const ADMIN_PASSWORD: &str = "ADMIN-PASSWORD-q7Zk2mV9xW4c";
const TENANT_PASSWORD: &str = "TENANT-PASSWORD-h3Rt8nB5yL1d";
const WRONG_PASSWORD: &str = "WRONG-PASSWORD-f6Gj0sP2uA7e";
const NEW_PASSWORD: &str = "NEW-PASSWORD-z9Xc4vK8mQ3w";
const RELAY_PASSWORD: &str = "RELAY-PASSWORD-d2Hn7bT1eY6r";
const API_KEY_ID_END: usize = 13;

struct SecretRig {
    rig: ApiRig,
    ring: Arc<SecretKeyRing>,
    root: Client,
    alice: Client,
    secrets: Vec<(&'static str, String)>,
    answers: Vec<String>,
}

impl SecretRig {
    async fn new(store: TestStore) -> Self {
        let ring = SecretKeyRing::open(&store.config, &KeyWrapper::Unprotected, &*store.clock).await;
        let ring = Arc::new(ring.expect("the key ring opens"));
        let rig = ApiRig::with(store, ApiSetup { secrets: ring.clone(), ..ApiSetup::default() }).await;
        let (root, alice) = (rig.signed_in("root").await, rig.signed_in("alice").await);
        Self { rig, ring, root, alice, secrets: Vec::new(), answers: Vec::new() }
    }

    fn keep(&mut self, name: &'static str, secret: &str) {
        assert!(secret.len() >= 20, "{name} is too short to be recognized");
        self.secrets.push((name, secret.to_owned()));
    }

    async fn show(&mut self, client: Client, path: &str) {
        self.answers.push(client.get(path).await.is_ok().text().to_owned());
    }

    async fn use_passwords(&mut self) {
        let users = "/api/v1/admin/users";
        let tenant_id = ids::compact(self.rig.acme.id);
        let carol =
            json!({ "userName": "carol", "role": "tenant", "tenantId": tenant_id, "password": TENANT_PASSWORD });
        let carol = self.root.post(users, carol).await.is_created();
        let reset = format!("{users}/{}/reset-password", carol.id());
        self.root.post(&reset, json!({ "password": NEW_PASSWORD })).await.is_ok();
        let wrong = self.rig.anonymous().sign_in("carol", WRONG_PASSWORD).await;
        wrong.is_problem(ErrorCode::Unauthorized);
        let change = json!({ "currentPassword": WRONG_PASSWORD, "newPassword": ADMIN_PASSWORD });
        self.alice.post("/api/v1/me/password", change).await.is_invalid(&["currentPassword"]);
        let dave = json!({ "userName": "dave", "role": "tenant", "tenantId": tenant_id });
        let dave = self.root.post(users, dave).await.is_created();
        self.keep("password of a new user", TENANT_PASSWORD);
        self.keep("password of a reset", NEW_PASSWORD);
        self.keep("wrong password", WRONG_PASSWORD);
        self.keep("password that was not accepted", ADMIN_PASSWORD);
        self.keep("generated password", dave.string("password"));
    }

    async fn use_api_keys(&mut self) {
        let keys = "/api/v1/api-keys";
        let key = json!({ "name": "ci", "scopes": ["read", "send", "webhooks"] });
        let created = self.alice.post(keys, key).await.is_created();
        let token = created.string("key");
        let client = self.rig.anonymous().with_key(token);
        client.get("/api/v1/messages").await.is_ok();
        let secret = &token[API_KEY_ID_END..];
        for wrong in [format!("{}AAA", &token[..token.len() - 3]), format!("egm_AAAAAAAA_{secret}")] {
            let refused = self.rig.anonymous().with_key(&wrong).get("/api/v1/messages").await;
            refused.is_problem(ErrorCode::Unauthorized);
        }

        self.alice.delete(&format!("{keys}/{}", created.id())).await.has_no_content();
        client.get("/api/v1/messages").await.is_problem(ErrorCode::Unauthorized);
        self.keep("API key", token);
        self.keep("secret part of an API key", secret);

        let credential = json!({ "username": "mailer" });
        let credential = self.alice.post("/api/v1/smtp-credentials", credential).await.is_created();
        self.keep("SMTP password", credential.string("password"));
    }

    async fn use_webhook_secrets(&mut self) {
        let hook = json!({ "url": "https://hooks.example.com/x", "event_types": ["*"] });
        let hook = self.alice.post("/api/v1/webhooks", hook).await.is_created();
        let path = format!("/api/v1/webhooks/{}", hook.id());
        let rotated = self.alice.post_nothing(&format!("{path}/rotate-secret")).await.is_ok();
        self.alice.post_nothing(&format!("{path}/test")).await.is_accepted();
        self.keep("webhook secret", hook.string("secret"));
        self.keep("new webhook secret", rotated.string("secret"));
        self.show(self.alice.clone(), &path).await;
    }

    async fn use_a_relay_password(&mut self) {
        let relay = json!({
            "name": "smarthost",
            "host": "smtp.relay.example",
            "tlsMode": "starttls",
            "userName": "relay-user",
            "password": RELAY_PASSWORD,
            "domains": ["a.example"],
        });
        let relay = self.root.post("/api/v1/admin/relay-routes", relay).await.is_created();
        let path = format!("/api/v1/admin/relay-routes/{}", relay.id());
        self.root.patch(&path, json!({ "priority": 5 })).await.is_ok();
        let unusable = json!({ "host": "not a host", "password": RELAY_PASSWORD });
        self.root.patch(&path, unusable).await.is_invalid(&["host"]);
        self.keep("relay password", RELAY_PASSWORD);
        self.show(self.root.clone(), &path).await;
    }

    async fn use_private_keys(&mut self) {
        let now = self.rig.now();
        let request = CertificateRequest::for_hosts(&["mail.secrets.test"]).with_rsa_key();
        let issued = request.valid(now - DAY, now + 90 * DAY).self_signed();
        let upload = json!({ "certificatePem": pem_of(&issued.encoded), "privateKeyPem": key_pem(&issued) });
        self.root.post("/api/v1/admin/certificates", upload).await.is_created();
        self.keep("key of a certificate", &part_of(&issued.key));

        let domain = self.alice.post("/api/v1/domains", json!({ "name": "secrets.example" })).await.is_created();
        let path = format!("/api/v1/domains/{}", domain.id());
        self.alice.post_nothing(&format!("{path}/dkim/rotate")).await.is_ok();
        let keys = self.rig.config.dkim_keys(domain.uuid()).await.expect("the keys are readable");
        assert_eq!(keys.len(), 2);
        for key in keys {
            let private_key = self.ring.unprotect(&key.private_key_protected, SecretPurpose::DkimKey);
            self.keep("DKIM key", &part_of(&private_key.expect("the key opens")));
        }

        self.show(self.alice.clone(), &format!("{path}/records")).await;
    }

    async fn read_every_list(&mut self) {
        for route in documented_routes() {
            let is_list = route.path.starts_with(API) && !route.path.contains('{') && route.path != ENDLESS_ANSWER;
            if route.method != "GET" || !is_list {
                continue;
            }

            let client = if route.path.contains("/admin/") { &self.root } else { &self.alice };
            self.answers.push(client.get(&route.path).await.text().to_owned());
        }
    }

    fn log(&self) -> String {
        let entries = self.rig.log.entries().into_iter();
        entries.map(|entry| format!("{entry:?}\n")).collect()
    }
}

fn part_of(key: &[u8]) -> String {
    STANDARD.encode(key)[100..164].to_owned()
}

fn files_below(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory).expect("a folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            files.extend(files_below(&path));
        } else {
            files.push(path);
        }
    }

    files
}

fn holds(content: &[u8], text: &str) -> bool {
    memchr::memmem::find(content, text.as_bytes()).is_some()
}

on_sqlite_store! {
    async fn no_secret_is_logged_shown_again_or_stored_in_the_clear(store) {
        let mut rig = SecretRig::new(store).await;
        rig.use_passwords().await;
        rig.use_api_keys().await;
        rig.use_webhook_secrets().await;
        rig.use_a_relay_password().await;
        rig.use_private_keys().await;
        rig.read_every_list().await;

        let (log, answers) = (rig.log(), rig.answers.concat());
        assert!(log.contains("Dashboard user created"), "{log}");
        for (name, secret) in &rig.secrets {
            assert!(!log.contains(secret), "the log holds the {name}");
            assert!(!answers.contains(secret), "an answer holds the {name}");
        }

        for text in ["PRIVATE KEY", "pbkdf2", "passwordHash"] {
            assert!(!log.contains(text) && !answers.contains(text), "{text}");
        }

        for text in ["Bearer ", "egm_", "whsec_"] {
            assert!(!log.contains(text), "{text}");
        }

        rig.rig.storage.close().await;
        let files = files_below(rig.rig.directory());
        assert!(files.len() >= 3, "{files:?}");
        for file in files {
            let content = std::fs::read(&file).expect("a file of the closed store");
            for (name, secret) in &rig.secrets {
                assert!(!holds(&content, secret), "{} holds the {name}", file.display());
            }

            assert!(!holds(&content, "PRIVATE KEY"), "{}", file.display());
        }
    }

    async fn a_stored_secret_opens_only_for_its_purpose(store) {
        let rig = SecretRig::new(store).await;
        let hook = json!({ "url": "https://hooks.example.com/x", "event_types": ["*"] });
        let hook = rig.alice.post("/api/v1/webhooks", hook).await.is_created();
        let stored = only(rig.rig.config.webhook_endpoints(None).await.expect("the endpoints are readable"));
        let secret = &stored.secret_protected;
        assert!(!holds(secret, "whsec_"));
        let opened = rig.ring.unprotect(secret, SecretPurpose::WebhookSecret);
        assert_eq!(opened.expect("the secret opens"), hook.string("secret").as_bytes());
        for other in [SecretPurpose::DkimKey, SecretPurpose::RelayPassword, SecretPurpose::TlsPrivateKey] {
            assert!(rig.ring.unprotect(secret, other).is_err(), "{}", other.name());
        }
    }

    async fn a_key_is_shown_once_in_an_answer_nobody_keeps(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let keys = "/api/v1/api-keys";
        let created = alice.post(keys, json!({ "name": "ci", "scopes": ["read"] })).await.is_created();
        assert_eq!(created.header("Cache-Control"), Some("no-store"));
        let secret = &created.string("key")[API_KEY_ID_END..];
        let own = rig.anonymous().with_key(created.string("key"));
        for answer in [alice.get(keys).await.is_ok(), own.get("/api/v1/me").await.is_ok()] {
            for text in [secret, "\"key\"", "keyHash"] {
                assert!(!answer.text().contains(text), "{}", answer.text());
            }
        }

        let stored = only(rig.config.api_keys(rig.acme.id).await.expect("the keys are readable"));
        assert!(!format!("{stored:?}").contains(secret));
    }
}
