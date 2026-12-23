use std::sync::{Arc, LazyLock};
use std::time::Duration;

use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::tls::material::pem_of;
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{AcmeRenewal, InboundActionKind, WebhookAttempt, WebhookAttemptResult};
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::action_rig::eventually;
use crate::api_inbound_messages::draft_for;
use crate::api_inbound_settings::inbound_of;
use crate::api_rig::{Answer, ApiRig, ApiSetup, Client};
use crate::api_storage_switch::{RecordingSwitch, destination_of};
use crate::certificate_samples::{certificate_for, key_pem, stored};
use crate::route_index::repository;
use crate::stores::{DAY, HOUR, MINUTE, TestStore, only};
use crate::typescript::Declarations;
use crate::user_rig::PASSWORD;

const HOOK: &str = "https://hooks.acme.example/x";
const UNKNOWN_MEMBER: &str = "Unknown member.";

static DASHBOARD_TYPES: LazyLock<Declarations> = LazyLock::new(|| {
    let read = |path: &str| std::fs::read_to_string(repository().join(path)).expect("the types can be read");
    Declarations::parse(&["web-shared/problem.ts", "dashboard/src/api/types.ts"].map(read).concat())
});

impl Answer {
    #[track_caller]
    fn fits(self, dashboard_type: &str) -> Self {
        let mismatches = DASHBOARD_TYPES.mismatches(dashboard_type, &self.json);
        assert!(mismatches.is_empty(), "not a {dashboard_type}: {mismatches:#?}\n{}", self.text());
        self
    }
}

struct Contract {
    api: ApiRig,
    alice: Client,
    root: Client,
}

impl Contract {
    async fn new(store: TestStore) -> Self {
        Self::with(store, ApiSetup::default()).await
    }

    async fn with(store: TestStore, setup: ApiSetup) -> Self {
        let api = ApiRig::with(store, setup).await;
        let (alice, root) = (api.signed_in("alice").await, api.signed_in("root").await);
        Self { api, alice, root }
    }

    async fn shows(&self, path: &str, dashboard_type: &str) -> Answer {
        self.alice.get(&format!("/api/v1/{path}")).await.is_ok().fits(dashboard_type)
    }

    async fn shows_admin(&self, path: &str, dashboard_type: &str) -> Answer {
        self.root.get(&format!("/api/v1/admin/{path}")).await.is_ok().fits(dashboard_type)
    }

    async fn asks(&self, path: &str) -> Answer {
        self.alice.post_nothing(&format!("/api/v1/{path}")).await
    }

    async fn posts(&self, path: &str, body: Value) -> Answer {
        self.alice.post(&format!("/api/v1/{path}"), body).await
    }

    async fn posts_as_admin(&self, path: &str, body: Value) -> Answer {
        self.root.post(&format!("/api/v1/admin/{path}"), body).await
    }

    async fn patches_as_admin(&self, path: &str, body: Value) -> Answer {
        self.root.patch(&format!("/api/v1/admin/{path}"), body).await
    }
}

on_both_stores! {
    async fn the_session_and_the_capabilities_fit(store) {
        let contract = Contract::new(store).await;
        contract.api.anonymous().get("/api/v1/capabilities").await.is_ok().fits("Capabilities");
        contract.shows("me", "Me").await;
        contract.root.get("/api/v1/me").await.is_ok().fits("Me");
        let signed_in = contract.api.anonymous().sign_in("alice", PASSWORD).await.is_ok();
        for member in ["user", "role", "tenantId"] {
            assert!(signed_in[member].is_string(), "{member}: {signed_in:?}");
        }
    }

    async fn messages_fit(store) {
        let contract = Contract::new(store).await;
        let message = json!({ "html": "<p>hello</p>", "tags": ["welcome"] });
        let id = contract.alice.send_message(message).await.is_accepted().fits("SendMessageResponse").id();
        contract.api.deliver_over_tls().await;
        contract.shows("messages", "Page<MessageSummary>").await;
        contract.shows(&format!("messages/{id}"), "MessageDetail").await;
        let events = contract.shows(&format!("messages/{id}/events"), "DeliveryEvent[]").await;
        assert!(events.text().contains("\"cipher\":\"TLS_AES_256_GCM_SHA384\""), "{events:?}");
        contract.asks(&format!("messages/{id}/resend")).await.is_accepted().fits("ResendResponse");

        let waiting = contract.alice.sent(json!({})).await;
        contract.asks(&format!("messages/{waiting}/cancel")).await.is_ok().fits("CancelMessageResponse");
        contract.api.anonymous().get("/api/v1/messages").await.is_problem(ErrorCode::Unauthorized).fits("Problem");
        contract.posts("messages", json!({})).await.is_problem(ErrorCode::ValidationFailed).fits("Problem");
        let unknown = format!("/api/v1/messages/{}", ids::compact(ids::new_id()));
        contract.alice.get(&unknown).await.is_problem(ErrorCode::MessageNotFound).fits("Problem");
    }

    async fn a_server_without_history_fits(store) {
        let store = store.reopen_with(|options| options.history.mode = HistoryMode::StatsOnly).await;
        let contract = Contract::new(store).await;
        let capabilities = contract.shows("capabilities", "Capabilities").await;
        assert_eq!(capabilities["history"]["mode"], "statsonly");
        let answer = contract.alice.get("/api/v1/messages").await.is_problem(ErrorCode::HistoryNotRecorded);
        assert_eq!(answer.fits("Problem").status, StatusCode::GONE);
    }

    async fn domains_fit(store) {
        let contract = Contract::new(store).await;
        let id = contract.posts("domains", json!({ "name": "new.example" })).await.is_created().fits("Domain").id();
        let (domain, records) = (format!("domains/{id}"), format!("domains/{id}/records"));
        contract.shows("domains", "Domain[]").await;
        contract.shows(&domain, "Domain").await;
        contract.shows(&records, "DomainRecords").await;
        contract.asks(&format!("{domain}/verify")).await.is_ok().fits("Domain");
        contract.shows(&records, "DomainRecords").await;
        contract.asks(&format!("{domain}/dkim/rotate")).await.is_ok().fits("Domain");
    }

    async fn suppressions_and_credentials_fit(store) {
        let contract = Contract::new(store).await;
        let suppression = json!({ "address": "bounce@example.org", "reason": "bounce" });
        contract.posts("suppressions", suppression).await.is_created().fits("Suppression");
        contract.shows("suppressions", "Page<Suppression>").await;

        let key = json!({ "name": "CI", "scopes": ["send", "read"] });
        let key = contract.posts("api-keys", key).await.is_created().fits("ApiKey");
        assert!(key.string("key").starts_with("egm_"));
        contract.shows("api-keys", "ApiKey[]").await;

        let credential = json!({ "username": "app-mailer" });
        let credential = contract.posts("smtp-credentials", credential).await.is_created().fits("SmtpCredential");
        assert!(!credential.string("password").is_empty());
        contract.shows("smtp-credentials", "SmtpCredential[]").await;
    }

    async fn webhooks_fit(store) {
        let contract = Contract::new(store).await;
        let webhook = json!({ "url": HOOK, "event_types": ["message.delivered"] });
        let created = contract.posts("webhooks", webhook).await.is_created().fits("Webhook");
        assert!(created.string("secret").starts_with("whsec_"));
        let webhook = format!("webhooks/{}", created.id());
        let test = contract.asks(&format!("{webhook}/test")).await.is_accepted();
        let call = only(contract.api.webhook_calls().await);
        let attempt = WebhookAttempt {
            outbox_id: call.id,
            at: contract.api.now(),
            status_code: Some(500),
            duration: Duration::from_millis(1200),
            error_class: Some("http_5xx".to_owned()),
            response_snippet: Some("oops".to_owned()),
            event_type: None,
        };
        let recorded = contract.api.webhooks.complete(call.id, &attempt, WebhookAttemptResult::Failed).await;
        recorded.expect("the attempt is recorded");

        contract.shows("webhooks", "Webhook[]").await;
        contract.shows(&webhook, "Webhook").await;
        contract.shows(&format!("{webhook}/attempts?limit=50"), "WebhookAttempt[]").await;
        contract.asks(&format!("webhook-events/{}/replay", test.string("outboxId"))).await.is_accepted();
        contract.asks(&format!("{webhook}/rotate-secret")).await.is_ok().fits("Webhook");
        let disabled = contract.alice.patch(&format!("/api/v1/{webhook}"), json!({ "enabled": false })).await;
        disabled.is_ok().fits("Webhook");
    }

    async fn statistics_and_settings_fit(store) {
        let store = store.reopen_with(|options| options.content.allow_attachment_storage = true).await;
        let contract = Contract::new(store).await;
        contract.alice.sent(json!({})).await;
        contract.api.deliver_over_tls().await;
        contract.api.statistics.flush().await.expect("the counters are saved");
        let statistics = contract.shows("stats", "StatsResponse").await;
        assert!(!statistics["rows"].as_array().expect("rows").is_empty(), "{statistics:?}");
        contract.shows("stats?granularity=day", "StatsResponse").await;
        contract.shows("stats/recent-events?limit=50", "RecentEvent[]").await;
        contract.shows("settings", "SettingsResponse").await;
        let change = json!({ "values": { "Content:StoreAttachments": true } });
        contract.alice.put("/api/v1/settings", change).await.is_ok().fits("SettingsResponse");
        contract.shows_admin("settings", "SettingsResponse").await;
        let change = json!({ "values": { "Retention:MetadataDays": 20 } });
        contract.root.put("/api/v1/admin/settings", change).await.is_ok().fits("SettingsResponse");
    }

    async fn tenants_and_users_fit(store) {
        let contract = Contract::new(store).await;
        contract.shows_admin("tenants", "Tenant[]").await;
        contract.posts_as_admin("tenants", json!({ "name": "Initech" })).await.is_created().fits("Tenant");
        let globex = format!("tenants/{}", ids::compact(contract.api.globex.id));
        contract.patches_as_admin(&globex, json!({ "status": "suspended" })).await.is_ok().fits("Tenant");

        let acme = ids::compact(contract.api.acme.id);
        let user = json!({ "userName": "contract.user", "role": "tenant", "tenantId": acme });
        let user = contract.posts_as_admin("users", user).await.is_created().fits("DashboardUser");
        assert!(!user.string("password").is_empty());
        let admin = json!({ "userName": "contract.admin", "role": "admin", "password": "a long enough password" });
        contract.posts_as_admin("users", admin).await.is_created().fits("DashboardUser");
        let user = format!("users/{}", user.id());
        contract.patches_as_admin(&user, json!({ "enabled": false })).await.is_ok().fits("DashboardUser");
        contract.posts_as_admin(&format!("{user}/reset-password"), json!({})).await.is_ok().fits("DashboardUser");
        contract.shows_admin("users", "DashboardUser[]").await;
        let passwords = json!({ "currentPassword": PASSWORD, "newPassword": "a brand new password" });
        contract.posts("me/password", passwords).await.has_no_content();
    }

    async fn the_state_of_the_server_fits(store) {
        let contract = Contract::new(store).await;
        let now = contract.api.now();
        let hosts = ["mx.egg.test"];
        let certificate = stored("default", &hosts, &certificate_for(&hosts, now, 60 * DAY), now);
        contract.api.config.upsert_certificate(&certificate).await.expect("the certificate is saved");
        let renewal = AcmeRenewal {
            certificate_name: "default".to_owned(),
            status: "failed".to_owned(),
            last_attempt_at: Some(now),
            next_attempt_at: Some(now + HOUR),
            failures: 3,
            last_error: Some("likely firewall problem".to_owned()),
            challenge_state_json: None,
            advice_json: None,
        };
        contract.api.config.upsert_acme_renewal(&renewal).await.expect("the renewal is saved");
        contract.shows_admin("status", "AdminStatus").await;
        contract.shows_admin("certificates", "CertificateInfo[]").await;
        contract.shows_admin("certificates/acme", "AcmeRenewal[]").await;

        let issued = certificate_for(&["up.example.test"], now, 60 * DAY);
        let upload = json!({ "certificatePem": pem_of(&issued.encoded), "privateKeyPem": key_pem(&issued) });
        contract.posts_as_admin("certificates", upload).await.is_created().fits("CertificateInfo");
        let order = json!({ "domains": ["mx.example.com"] });
        contract.posts_as_admin("certificates/acme", order).await.is_problem(ErrorCode::NotReady).fits("Problem");

        contract.shows_admin("maintenance", "MaintenanceState").await;
        contract.root.post_nothing("/api/v1/admin/maintenance/run").await.is_accepted();
        eventually("the maintenance ends", async || {
            contract.shows_admin("maintenance", "MaintenanceState").await["running"] == false
        }).await;
        let state = contract.shows_admin("maintenance", "MaintenanceState").await;
        assert!(!state["reports"].as_array().expect("reports").is_empty(), "{state:?}");
    }

    async fn relay_routes_and_tls_policies_fit(store) {
        let contract = Contract::new(store).await;
        let route = json!({
            "name": "backup",
            "host": "smtp.relay.example",
            "tlsMode": "verify",
            "userName": "u",
            "password": "p",
            "domains": ["partner.example"],
        });
        let route = contract.posts_as_admin("relay-routes", route).await.is_created().fits("RelayRoute");
        contract.shows_admin("relay-routes", "RelayRoute[]").await;
        let route = format!("relay-routes/{}", route.id());
        contract.shows_admin(&route, "RelayRoute").await;
        contract.patches_as_admin(&route, json!({ "enabled": false })).await.is_ok().fits("RelayRoute");

        let policy = json!({ "domainPattern": "*.bank.example", "level": "verify" });
        let policy = contract.posts_as_admin("tls-policies", policy).await.is_created().fits("TlsPolicy");
        contract.shows_admin("tls-policies", "TlsPolicy[]").await;
        let policy = format!("tls-policies/{}", policy.id());
        contract.patches_as_admin(&policy, json!({ "level": "none" })).await.is_ok().fits("TlsPolicy");
    }

    async fn the_storage_switch_fits(store) {
        let switch = Arc::new(RecordingSwitch::default());
        let destination = destination_of(&store);
        let setup = ApiSetup { storage_switch: switch, ..ApiSetup::default() };
        let contract = Contract::with(store, setup).await;
        let mut request = json!({
            "to": destination.name,
            "target": destination.body,
            "include": ["queue", "history"],
            "mode": "quiesce",
        });
        let report = contract.posts_as_admin("storage/switch/preflight", request.clone()).await;
        report.is_ok().fits("PreflightReport");
        request["exportPassphrase"] = json!("twelve chars!");
        request["confirmation"] = json!(format!("switch to {}", destination.name));
        contract.posts_as_admin("storage/switch/start", request).await.is_accepted().fits("SwitchStatus");
        contract.shows_admin("storage/switch", "SwitchStatus").await;
        for step in ["confirm", "activate", "rollback", "finalize"] {
            let status = contract.root.post_nothing(&format!("/api/v1/admin/storage/switch/{step}")).await;
            status.is_ok().fits("SwitchStatus");
        }
    }

    async fn a_server_that_cannot_switch_its_storage_fits(store) {
        Contract::new(store).await.shows_admin("storage/switch", "SwitchStatus").await;
    }

    async fn inbound_mail_fits(store) {
        let contract = Contract::new(store).await;
        let domain = contract.api.domain_of(&contract.api.acme).await;
        let inbound = inbound_of(&domain);
        let settings = json!({ "enabled": true, "maxStoredBytes": 5_000_000, "retentionDays": null });
        contract.alice.patch(&inbound, settings).await.is_ok().fits("InboundSettings");
        contract.alice.get(&inbound).await.is_ok().fits("InboundSettings");

        let routes = format!("{inbound}/routes");
        let probe = format!("{routes}/match?address=support@example.com");
        contract.alice.get(&probe).await.is_ok().fits("InboundRouteProbe");
        let route = json!({
            "name": "help",
            "match": { "kind": "address", "localPart": "support", "plusAddressing": true },
            "action": { "kind": "store" },
        });
        let route = contract.alice.post(&routes, route).await.is_created().fits("InboundRoute");
        contract.alice.get(&routes).await.is_ok().fits("InboundRoute[]");
        let one_route = format!("{routes}/{}", route.id());
        contract.alice.patch(&one_route, json!({ "enabled": false })).await.is_ok().fits("InboundRoute");
        contract.alice.patch(&one_route, json!({ "enabled": true })).await.is_ok().fits("InboundRoute");
        contract.alice.get(&probe).await.is_ok().fits("InboundRouteProbe");

        let received_at = contract.api.now() - MINUTE;
        let messages = [InboundActionKind::Store, InboundActionKind::Webhook, InboundActionKind::Discard];
        let drafts: Vec<_> = messages.map(|kind| draft_for(&domain, received_at, kind)).into();
        let ids: Vec<_> = drafts.iter().map(|draft| ids::compact(draft.id)).collect();
        contract.api.inbound.accept(drafts).await.expect("the messages are stored");
        contract.shows("inbound/messages", "Page<InboundMessageSummary>").await;
        for id in ids {
            contract.shows(&format!("inbound/messages/{id}"), "InboundMessageDetail").await;
        }

        contract.shows("inbound/usage", "InboundUsage").await;
    }
}

struct RequestType {
    name: &'static str,
    method: Method,
    path: String,
    nest: fn(Value) -> Value,
}

struct Existing {
    inbound: String,
    inbound_route: String,
    relay_route: String,
    tls_policy: String,
}

fn request_types(existing: Existing) -> Vec<RequestType> {
    let Existing { inbound, inbound_route, relay_route, tls_policy } = existing;
    let to_type = |name, method, path: String, nest| RequestType { name, method, path, nest };
    let whole: fn(Value) -> Value = |body| body;
    let new_inbound_route = format!("{inbound}/routes");
    let switch = "/api/v1/admin/storage/switch";
    vec![
        to_type("SendMessageRequest", Method::POST, "/api/v1/messages".into(), whole),
        to_type(
            "SendMessageRequest.attachments",
            Method::POST,
            "/api/v1/messages".into(),
            |file| json!({ "attachments": [file] }),
        ),
        to_type("CreateUserRequest", Method::POST, "/api/v1/admin/users".into(), whole),
        to_type("SwitchRequest", Method::POST, format!("{switch}/preflight"), whole),
        to_type("SwitchStartRequest", Method::POST, format!("{switch}/start"), whole),
        to_type(
            "SwitchTargetConfig",
            Method::POST,
            format!("{switch}/preflight"),
            |target| json!({ "target": target }),
        ),
        to_type("RelayRouteCreate", Method::POST, "/api/v1/admin/relay-routes".into(), whole),
        to_type("RelayRoutePatch", Method::PATCH, relay_route, whole),
        to_type("TlsPolicyCreate", Method::POST, "/api/v1/admin/tls-policies".into(), whole),
        to_type("TlsPolicyPatch", Method::PATCH, tls_policy, whole),
        to_type("InboundSettingsPatch", Method::PATCH, inbound, whole),
        to_type("InboundRouteInput", Method::POST, new_inbound_route.clone(), whole),
        to_type("InboundRouteInput", Method::PATCH, inbound_route, whole),
        to_type("InboundRouteMatch", Method::POST, new_inbound_route.clone(), |rule| json!({ "match": rule })),
        to_type("InboundRouteAction", Method::POST, new_inbound_route, |action| json!({ "action": action })),
    ]
}

on_sqlite_store! {
    async fn every_member_the_dashboard_sends_is_known(store) {
        let contract = Contract::new(store).await;
        let inbound = inbound_of(&contract.api.domain_of(&contract.api.acme).await);
        let route = json!({ "match": { "kind": "catch_all" }, "action": { "kind": "store" } });
        let route = contract.alice.post(&format!("{inbound}/routes"), route).await.is_created();
        let relay = json!({ "name": "backup", "host": "smtp.relay.example", "domains": ["partner.example"] });
        let relay = contract.posts_as_admin("relay-routes", relay).await.is_created();
        let policy = json!({ "domainPattern": "*.bank.example", "level": "verify" });
        let policy = contract.posts_as_admin("tls-policies", policy).await.is_created();
        let existing = Existing {
            inbound_route: format!("{inbound}/routes/{}", route.id()),
            inbound,
            relay_route: format!("/api/v1/admin/relay-routes/{}", relay.id()),
            tls_policy: format!("/api/v1/admin/tls-policies/{}", policy.id()),
        };
        for request in request_types(existing) {
            let client = if request.path.contains("/admin/") { &contract.root } else { &contract.alice };
            let is_known = async |member: &str| {
                let body = (request.nest)(json!({ member: null })).to_string();
                let answer = client.send_json(request.method.clone(), &request.path, &body).await;
                !answer.text().contains(UNKNOWN_MEMBER)
            };
            for member in DASHBOARD_TYPES.members_of(request.name) {
                assert!(is_known(member).await, "{}.{member} is refused by {}", request.name, request.path);
            }

            assert!(!is_known("invented").await, "{} accepts everything", request.path);
        }
    }
}
