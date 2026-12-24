use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::{BoxFuture, ids};
use eggmail_observability::health::HealthCheck;
use eggmail_observability::{HealthReport, HealthWarning, MetricCatalog};
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::{ApiError, ErrorCode};
use eggmail_server::error::ServerError;
use eggmail_server::storage_switch::{
    Preflight, StorageSwitch, SwitchError, SwitchRequest, SwitchResult, SwitchStatus,
};
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{AcmeRenewal, StoredCertificate};
use eggmail_storage::{StorageBackend, StorageError, StorageErrorKind};
use http::{Method, StatusCode, header};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, ApiSetup, NoSwitch, texts_of, with_settings};
use crate::stores::{DAY, HOUR, MINUTE, TestStore};

const DOMAINS: &str = "/api/v1/domains";
const NEW_DOMAIN: &str = r#"{"name":"example.net"}"#;
const PAST_THE_HEALTH_CACHE: Duration = Duration::from_secs(10);

const ERROR_CODES: [(&str, u16); 23] = [
    ("unauthorized", 401),
    ("forbidden", 403),
    ("not_found", 404),
    ("validation_failed", 400),
    ("rate_limited", 429),
    ("domain_not_verified", 403),
    ("payload_too_large", 413),
    ("idempotency_conflict", 409),
    ("history_not_recorded", 410),
    ("body_expired", 410),
    ("content_not_recorded", 410),
    ("object_missing", 410),
    ("message_not_found", 404),
    ("attachments_not_stored", 409),
    ("not_ready", 503),
    ("query_too_slow", 503),
    ("conflict", 409),
    ("unsupported_media_type", 415),
    ("server_error", 500),
    ("tenant_disabled", 403),
    ("inbound_body_gone", 410),
    ("password_change_required", 403),
    ("second_factor_required", 403),
];

type CheckResult = Result<HealthReport, Box<dyn Error + Send + Sync>>;

struct DatabaseCheck(fn() -> CheckResult);

impl HealthCheck for DatabaseCheck {
    fn name(&self) -> &str {
        "database"
    }

    fn check(&self) -> BoxFuture<'_, CheckResult> {
        Box::pin(async { self.0() })
    }
}

fn refused_by_the_database() -> CheckResult {
    Err("password authentication failed for user \"eggmail\" at db.internal:5432".into())
}

fn database_is_down() -> CheckResult {
    let warning = HealthWarning { code: "database_down".to_owned(), message: "The database is down.".to_owned() };
    let details = [("x".to_owned(), "secret-detail".to_owned())].into();
    Ok(HealthReport { is_ready: false, warnings: vec![warning], details })
}

fn with_check(check: fn() -> CheckResult) -> ApiSetup {
    ApiSetup { health_checks: vec![Arc::new(DatabaseCheck(check))], ..ApiSetup::default() }
}

fn warning_codes(answer: &Answer) -> Vec<&str> {
    texts_of(answer["warnings"].as_array().expect("a list of warnings"), "code")
}

fn warning_of<'a>(answer: &'a Answer, code: &str) -> &'a str {
    let warnings = answer["warnings"].as_array().expect("a list of warnings");
    let warning = warnings.iter().find(|warning| warning["code"] == code);
    warning.and_then(|warning| warning["message"].as_str()).unwrap_or_else(|| panic!("{code}: {answer:?}"))
}

fn certificate(store: &TestStore, name: &str, source: &str, lifetime: Duration) -> StoredCertificate {
    let now = store.now();
    StoredCertificate {
        id: ids::new_id(),
        name: name.to_owned(),
        subjects: vec!["mx.test".to_owned()],
        not_before: now - DAY,
        not_after: now + lifetime,
        chain_pem: String::new(),
        private_key_protected: vec![1],
        source: source.to_owned(),
        thumbprint: "AA".to_owned(),
        active: true,
        version: 0,
        created_at: now,
    }
}

async fn save_certificate(store: &TestStore, certificate: &StoredCertificate) {
    store.config.upsert_certificate(certificate).await.expect("the certificate is saved");
}

async fn capabilities(rig: &ApiRig) -> Answer {
    rig.clock.advance(PAST_THE_HEALTH_CACHE);
    rig.anonymous().get("/api/v1/capabilities").await.is_ok()
}

async fn problem_of(error: ApiError) -> (StatusCode, Option<String>, Value) {
    let (parts, body) = error.to_problem("req_1").into_parts();
    let retry_after = parts.headers.get(header::RETRY_AFTER).map(|value| value.to_str().expect("text").to_owned());
    let body = body.collect().await.expect("a readable problem").to_bytes();
    (parts.status, retry_after, serde_json::from_slice(&body).expect("a problem is JSON"))
}

#[test]
fn error_codes_and_their_status_are_a_fixed_contract() {
    let codes: Vec<_> = ErrorCode::ALL.iter().map(|code| (code.name(), code.status().as_u16())).collect();
    assert_eq!(codes, ERROR_CODES);
}

#[tokio::test]
async fn storage_failures_never_show_their_details() {
    let failure = |kind| StorageError::new(kind, "could not connect to db.internal:5432 with password secret");
    let cases = [
        (StorageErrorKind::Unavailable, ErrorCode::NotReady, Some("5")),
        (StorageErrorKind::Full, ErrorCode::NotReady, Some("5")),
        (StorageErrorKind::Retryable, ErrorCode::NotReady, Some("5")),
        (StorageErrorKind::QueryTimeout, ErrorCode::QueryTooSlow, None),
        (StorageErrorKind::Conflict(None), ErrorCode::Conflict, None),
        (StorageErrorKind::Damaged, ErrorCode::ServerError, None),
        (StorageErrorKind::Failed, ErrorCode::ServerError, None),
        (StorageErrorKind::InvalidInput, ErrorCode::ServerError, None),
    ];
    for (kind, code, retry_after) in cases {
        for error in [ApiError::from(failure(kind)), ServerError::new("wrapped").caused_by(failure(kind)).into()] {
            let (status, waits, problem) = problem_of(error).await;
            assert_eq!(status, code.status(), "{kind:?}");
            assert_eq!(problem["code"], code.name(), "{kind:?}");
            assert_eq!(waits.as_deref(), retry_after, "{kind:?}");
            let shown = problem.to_string();
            assert!(!shown.contains("db.internal") && !shown.contains("secret"), "{shown}");
        }
    }

    let (.., slow) = problem_of(failure(StorageErrorKind::QueryTimeout).into()).await;
    assert!(slow["detail"].as_str().is_some_and(|detail| detail.contains("Narrow it")), "{slow}");
}

struct BrokenSwitch;

impl StorageSwitch for BrokenSwitch {
    fn preflight(&self, request: SwitchRequest) -> BoxFuture<'_, SwitchResult<Preflight>> {
        NoSwitch.preflight(request)
    }

    fn start(&self, _request: SwitchRequest, _export_passphrase: String) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.status()
    }

    fn status(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Box::pin(async { Err(SwitchError::Failed(ServerError::new("connection string Host=secret"))) })
    }

    fn confirm(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.status()
    }

    fn activate(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.status()
    }

    fn roll_back(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.status()
    }

    fn finalize(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.status()
    }
}

on_both_stores! {
    async fn a_failing_health_check_shows_no_exception_text(store) {
        let rig = ApiRig::with(store, with_check(refused_by_the_database)).await;
        let ready = rig.anonymous().get("/readyz").await.has_status(StatusCode::SERVICE_UNAVAILABLE);
        let capabilities = rig.anonymous().get("/api/v1/capabilities").await.is_ok();
        for answer in [&ready, &capabilities] {
            assert!(warning_codes(answer).contains(&"database_check_failed"), "{answer:?}");
            assert!(!answer.text().contains("db.internal") && !answer.text().contains("password"), "{answer:?}");
        }

        assert!(rig.logged().iter().any(|line| line.contains("db.internal")), "{:?}", rig.logged());
    }

    async fn readiness_fails_with_a_retry_hint_and_without_details(store) {
        let rig = ApiRig::with(store, with_check(database_is_down)).await;
        let ready = rig.anonymous().get("/readyz").await.has_status(StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(ready["status"], "not_ready");
        assert_eq!(ready.header("Retry-After"), Some("5"));
        assert_eq!(warning_of(&ready, "database_down"), "The database is down.");
        assert!(!ready.text().contains("secret-detail"), "{ready:?}");
        assert_eq!(rig.anonymous().get("/healthz").await.is_ok()["status"], "ok");
    }

    async fn liveness_and_readiness_need_no_credentials(store) {
        let rig = ApiRig::new(store).await;
        assert_eq!(rig.anonymous().get("/healthz").await.is_ok()["status"], "ok");
        let ready = rig.anonymous().get("/readyz").await.is_ok();
        assert_eq!(ready["status"], "ready");
        assert!(ready["warnings"].is_array(), "{ready:?}");
        assert_eq!(ready.header("Cache-Control"), Some("no-store"));
    }

    async fn an_unexpected_failure_is_a_generic_server_error(store) {
        let setup = ApiSetup { storage_switch: Arc::new(BrokenSwitch), ..ApiSetup::default() };
        let rig = ApiRig::with(store, setup).await;
        let answer = rig.signed_in("root").await.get("/api/v1/admin/storage/switch").await;
        let answer = answer.is_problem(ErrorCode::ServerError);
        assert!(!answer.text().to_lowercase().contains("connection string"), "{answer:?}");
        let request_id = answer.string("request_id");
        let is_logged = |line: &String| line.starts_with("Error api:") && line.contains(request_id);
        assert!(rig.logged().iter().any(is_logged), "{:?}", rig.logged());
    }

    async fn unknown_paths_and_methods_are_not_found(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let answer = key.get("/api/v1/nope/at/all").await.is_problem(ErrorCode::NotFound);
        assert!(answer.string("detail").contains("/api/v1/nope/at/all"), "{answer:?}");
        let refused =
            [(Method::PUT, DOMAINS), (Method::DELETE, "/api/v1/me"), (Method::GET, "/api/v1/session")];
        for (method, path) in refused {
            let answer = key.send(method.clone(), path, None, Bytes::new()).await.is_problem(ErrorCode::NotFound);
            assert!(answer.string("detail").contains(&format!("{method} {path}")), "{answer:?}");
        }
    }

    async fn a_body_that_does_not_fit_names_the_member(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.key_with(&rig.acme, &[Scope::Domains]).await;
        let unknown = key.post(DOMAINS, json!({ "name": "example.net", "colour": "blue" })).await;
        let unknown = unknown.is_invalid(&["colour"]);
        assert_eq!(unknown["errors"][0]["message"], "Unknown member.");
        for (body, field) in [
            (r#"{"name":42}"#, "name"),
            ("{not json", "$"),
            ("null", "$"),
            ("[]", "$"),
            ("42", "$"),
            ("   ", "$"),
            (r#"{"name":"example.net"} {}"#, "$"),
        ] {
            key.send_json(Method::POST, DOMAINS, body).await.is_invalid(&[field]);
        }
    }

    async fn null_list_items_are_refused(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        key.send_message(json!({ "attachments": [null] })).await.is_invalid(&["attachments[0]"]);
        key.send_message(json!({ "headers": { "X-A": null } })).await.is_invalid(&["headers"]);
        key.send_message(json!({ "to": [null] })).await.is_invalid(&["to[0]"]);
        key.send_message(json!({ "tags": [null] })).await.is_invalid(&["tags[0]"]);
        let hook = json!({ "url": "https://x.example.com/h", "event_types": [null] });
        key.post("/api/v1/webhooks", hook).await.is_invalid(&["event_types[0]"]);
        key.post("/api/v1/api-keys", json!({ "name": "n", "scopes": [null] })).await.is_invalid(&["scopes[0]"]);
        let raw = json!({ "from": "a@example.com", "to": [null], "raw": "QQ==" });
        key.post("/api/v1/messages/raw", raw).await.is_invalid(&["to[0]"]);
    }

    async fn only_json_bodies_are_read(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.key_with(&rig.acme, &[Scope::Domains]).await;
        let post = async |content_type: Option<&str>, body: &'static str| {
            key.send(Method::POST, DOMAINS, content_type, Bytes::from_static(body.as_bytes())).await
        };
        let refused =
            [None, Some("text/plain"), Some("text/html"), Some("text/plain; x=+json"), Some("application/jsonx")];
        for content_type in refused {
            post(content_type, NEW_DOMAIN).await.is_problem(ErrorCode::UnsupportedMediaType);
        }

        post(Some("application/json"), "").await.is_invalid(&["$"]);
        post(Some("application/json; charset=utf-8"), NEW_DOMAIN).await.is_created();
        post(Some("application/vnd.eggmail+json"), r#"{"name":"y.example"}"#).await.is_created();
    }

    async fn an_oversized_body_is_refused_before_it_is_parsed(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:MaxBodyBytes", "2048")])).await;
        let key = rig.key_with(&rig.acme, &[Scope::Domains]).await;
        let name = format!("{}.test", "a".repeat(4096));
        key.post(DOMAINS, json!({ "name": name })).await.is_problem(ErrorCode::PayloadTooLarge);
        let domains = rig.config.domains(Some(rig.acme.id)).await.expect("the domains are readable");
        let names: Vec<_> = domains.iter().map(|domain| domain.name.as_str()).collect();
        assert_eq!(names, ["example.com"]);
    }

    async fn every_answer_has_a_request_id_and_forbids_caching_and_sniffing(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let answers = [
            key.get(DOMAINS).await.is_ok(),
            key.get("/api/v1/me").await.is_ok(),
            rig.anonymous().get(DOMAINS).await.is_problem(ErrorCode::Unauthorized),
            key.get("/api/v1/nope").await.is_problem(ErrorCode::NotFound),
        ];
        let mut request_ids = std::collections::HashSet::new();
        for answer in &answers {
            let request_id = answer.header("X-Request-Id").expect("a request id");
            assert!(request_id.starts_with("req_"), "{request_id}");
            assert!(request_ids.insert(request_id), "{request_id} was used twice");
            assert_eq!(answer.header("Cache-Control"), Some("no-store"));
            assert_eq!(answer.header("X-Content-Type-Options"), Some("nosniff"));
            if answer["request_id"].is_string() {
                assert_eq!(answer.string("request_id"), request_id);
            }
        }
    }

    async fn capabilities_describe_the_server(store) {
        let backend = match store.options.backend {
            StorageBackend::Sqlite => "sqlite",
            StorageBackend::Postgres => "postgres",
        };
        let rig = ApiRig::new(store).await;
        let answer = rig.anonymous().get("/api/v1/capabilities").await.is_ok();
        assert_eq!(answer.string("version"), eggmail_core::VERSION);
        assert_eq!(answer["backend"], backend);
        assert_eq!(answer["history"], json!({ "mode": "full" }));
        assert_eq!(answer["content"], json!({ "retentionDays": 7, "storeAttachments": false }));
        assert_eq!(answer["limits"], json!({ "maxMessageBytes": 26_214_400, "maxRecipients": 50 }));
        assert_eq!(answer["inbound"], json!({ "enabled": false }));
        assert!(answer["warnings"].is_array(), "{answer:?}");
    }

    async fn capabilities_name_the_history_mode(store) {
        let store = store.reopen_with(|options| options.history.mode = HistoryMode::StatsOnly).await;
        let rig = ApiRig::new(store).await;
        assert_eq!(capabilities(&rig).await["history"]["mode"], "statsonly");
    }

    async fn weak_certificates_are_warnings(store) {
        let rig = ApiRig::new(store).await;
        let self_signed = certificate(&rig, "selfsigned:mx.test", "selfsigned", 300 * DAY);
        save_certificate(&rig, &self_signed).await;
        assert!(warning_codes(&capabilities(&rig).await).contains(&"self_signed_certificate"));

        let mut issued = certificate(&rig, "default", "acme", 5 * DAY);
        save_certificate(&rig, &issued).await;
        save_certificate(&rig, &StoredCertificate { active: false, ..self_signed }).await;
        let answer = capabilities(&rig).await;
        assert!(warning_codes(&answer).contains(&"certificate_expiring"), "{answer:?}");
        assert!(!warning_codes(&answer).contains(&"self_signed_certificate"), "{answer:?}");

        issued.not_after = rig.now() - MINUTE;
        save_certificate(&rig, &issued).await;
        assert!(warning_codes(&capabilities(&rig).await).contains(&"certificate_expired"));
    }

    async fn a_failing_certificate_order_is_a_warning_until_it_succeeds(store) {
        let acme = [("Acme:Enabled", "true"), ("Acme:Domains:0", "mx.example.com")];
        let rig = ApiRig::with(store, with_settings(&acme)).await;
        let now = rig.now();
        let renewal = AcmeRenewal {
            certificate_name: "default".to_owned(),
            status: "failed".to_owned(),
            last_attempt_at: Some(now),
            next_attempt_at: Some(now + 40 * MINUTE),
            failures: 3,
            last_error: Some("Authorization for mx.example.com ended as Invalid: likely firewall problem".to_owned()),
            challenge_state_json: None,
            advice_json: None,
        };
        save_certificate(&rig, &certificate(&rig, "selfsigned:mx.test", "selfsigned", 300 * DAY)).await;
        assert!(warning_codes(&capabilities(&rig).await).contains(&"acme_pending"));

        rig.config.upsert_acme_renewal(&renewal).await.expect("the renewal is saved");
        let answer = capabilities(&rig).await;
        let message = warning_of(&answer, "acme_failing");
        for part in [
            "failed 3 times in a row",
            "the CA could not validate the challenge",
            "Next attempt: 2026-10-12 13:10 UTC",
            "self-signed",
        ] {
            assert!(message.contains(part), "{part}: {message}");
        }

        assert!(!message.contains("firewall"), "{message}");
        assert!(warning_codes(&answer).contains(&"self_signed_certificate"), "{answer:?}");
        let renewals = rig.signed_in("root").await.get("/api/v1/admin/certificates/acme").await.is_ok();
        let last_error = renewals.json[0]["lastError"].as_str().expect("the full error");
        assert!(last_error.contains("likely firewall problem"), "{last_error}");

        let issued = AcmeRenewal {
            status: "issued".to_owned(),
            next_attempt_at: None,
            failures: 0,
            last_error: None,
            ..renewal
        };
        rig.config.upsert_acme_renewal(&issued).await.expect("the renewal is saved");
        save_certificate(&rig, &certificate(&rig, "default", "acme", 80 * DAY)).await;
        let answer = capabilities(&rig).await;
        let codes = warning_codes(&answer);
        assert!(!codes.iter().any(|code| code.starts_with("acme_") || *code == "self_signed_certificate"), "{codes:?}");
    }

    async fn metrics_are_for_private_networks_and_not_for_proxies(store) {
        let setup = ApiSetup { metrics: Some(Arc::new(MetricCatalog::default())), ..ApiSetup::default() };
        let rig = ApiRig::with(store, setup).await;
        for address in ["127.0.0.1", "10.1.2.3", "::1", "::ffff:10.1.2.3"] {
            let answer = rig.anonymous().at_address(address).get("/metrics").await.is_ok();
            assert!(answer.header("Content-Type").is_some_and(|value| value.starts_with("text/plain")));
            assert_eq!(answer.header("Cache-Control"), Some("no-store"));
        }

        rig.anonymous().at_address("203.0.113.50").get("/metrics").await.has_status(StatusCode::FORBIDDEN);
        for (name, value) in [("X-Forwarded-For", "203.0.113.50"), ("Forwarded", "for=203.0.113.50")] {
            rig.anonymous().with(name, value).get("/metrics").await.has_status(StatusCode::FORBIDDEN);
        }
    }

    async fn metrics_networks_can_be_chosen(store) {
        let networks = [("Api:MetricsAllowedNetworks:0", "203.0.113.0/24")];
        let setup = ApiSetup { metrics: Some(Arc::new(MetricCatalog::default())), ..with_settings(&networks) };
        let rig = ApiRig::with(store, setup).await;
        rig.anonymous().at_address("203.0.113.50").get("/metrics").await.is_ok();
        rig.anonymous().get("/metrics").await.has_status(StatusCode::FORBIDDEN);
    }

    async fn metrics_can_be_switched_off(store) {
        let rig = ApiRig::new(store).await;
        rig.anonymous().get("/metrics").await.has_status(StatusCode::NOT_FOUND);
    }

    async fn times_outside_this_century_are_refused(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for (path, field) in [
            ("/api/v1/stats?to=0001-01-01T00:00:00Z", "to"),
            ("/api/v1/stats?from=9999-12-31T00:00:00Z", "from"),
            ("/api/v1/messages?from=1000-01-01", "from"),
            ("/api/v1/messages?to=yesterday", "to"),
        ] {
            key.get(path).await.is_invalid(&[field]);
        }

        let accepted_times =
            ["2026-10-01", "2026-10-01T10:00:00Z", "2026-10-01T10:00:00.123%2B07:00", "2026-10-01T10:00:00"];
        for accepted in accepted_times {
            key.get(&format!("/api/v1/messages?from={accepted}")).await.is_ok();
        }
    }
}

on_sqlite_store! {
    async fn writing_without_a_sync_is_a_warning_with_advice(store) {
        let rig = ApiRig::new(store).await;
        let answer = rig.anonymous().get("/api/v1/capabilities").await.is_ok();
        assert!(warning_of(&answer, "sqlite_sync_off").contains("synchronous=OFF"));
    }

    async fn a_health_report_is_kept_for_five_seconds(store) {
        let rig = ApiRig::new(store).await;
        assert!(!warning_codes(&capabilities(&rig).await).contains(&"self_signed_certificate"));
        save_certificate(&rig, &certificate(&rig, "selfsigned:mx.test", "selfsigned", HOUR)).await;
        rig.clock.advance(Duration::from_secs(4));
        let early = rig.anonymous().get("/api/v1/capabilities").await.is_ok();
        assert!(!warning_codes(&early).contains(&"self_signed_certificate"), "{early:?}");
        rig.clock.advance(Duration::from_secs(1));
        let late = rig.anonymous().get("/api/v1/capabilities").await.is_ok();
        assert!(warning_codes(&late).contains(&"self_signed_certificate"), "{late:?}");
    }
}
