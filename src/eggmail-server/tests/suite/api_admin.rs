use eggmail_core::{ids, timestamps};
use eggmail_dsn::BounceTokens;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::secrets::bounce_keys::{RELOAD_INTERVAL, load_or_create};
use eggmail_server::tls::self_signed;
use eggmail_storage::StorageBackend;
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_testkit::PlainSecrets;
use serde_json::{Value, json};

use crate::action_rig::eventually;
use crate::api_rig::{Answer, ApiRig, Client, items_of, one_with, text_of, texts_of};
use crate::stores::{DAY, SECOND, TestStore, only};

const TENANTS: &str = "/api/v1/admin/tenants";
const STATUS: &str = "/api/v1/admin/status";
const MAINTENANCE: &str = "/api/v1/admin/maintenance";
const BOUNCE_KEYS: &str = "/api/v1/admin/verp-keys";
const ROTATE: &str = "/api/v1/admin/verp-keys/rotate";

impl ApiRig {
    fn acme_path(&self) -> String {
        format!("{TENANTS}/{}", ids::compact(self.acme.id))
    }

    async fn with_bounce_key(store: TestStore) -> Self {
        let rig = Self::new(store).await;
        let clock = rig.clock.as_ref();
        load_or_create(&rig.config, &PlainSecrets, clock).await.expect("the first bounce key is created");
        rig
    }

    async fn bounce_key_ids(&self) -> Vec<u8> {
        let keys = self.config.verp_keys().await.expect("the bounce keys are readable");
        keys.iter().map(|key| key.key_id).collect()
    }

    async fn is_being_switched(&self, role: SwitchRole, stage: SwitchStage) {
        let state = SwitchState { switch_id: ids::new_id(), role, stage, updated_at: self.now(), detail: None };
        self.transfer.set_state(&state).await.expect("the switch state is saved");
    }

    async fn stored_bounce_tokens(&self) -> BounceTokens {
        let ring = load_or_create(&self.config, &PlainSecrets, self.clock.as_ref()).await;
        BounceTokens::new(ring.expect("the bounce keys are readable").into())
    }
}

impl Client {
    async fn create_tenant(&self, name: &str) -> Answer {
        self.post(TENANTS, json!({ "name": name })).await
    }
}

on_both_stores! {
    async fn tenants_are_listed_created_renamed_and_suspended(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let list = admin.get(TENANTS).await.is_ok();
        assert_eq!(texts_of(items_of(&list.json), "name"), ["Acme Corp", "Globex"]);
        let acme = json!({
            "id": ids::compact(rig.acme.id),
            "name": "Acme Corp",
            "slug": "acme",
            "status": "active",
            "externalId": null,
            "createdAt": timestamps::iso_milliseconds(rig.acme.created_at),
            "storeAttachments": false,
            "quotaBytes": null,
        });
        assert_eq!(list.json[0], acme);

        let created = admin.create_tenant("  Initech Ltd  ").await.is_created();
        let path = format!("{TENANTS}/{}", created.id());
        assert_eq!(created.header("Location"), Some(path.as_str()));
        assert_eq!((created.string("name"), created.string("slug")), ("Initech Ltd", "initech-ltd"));
        assert_eq!(created.string("status"), "active");
        let stored = rig.config.tenant_by_slug("initech-ltd").await.expect("the tenants are readable");
        assert_eq!(stored.map(|tenant| tenant.id), Some(created.uuid()));

        assert_eq!(admin.patch(&path, json!({ "name": "Initech" })).await.is_ok().string("name"), "Initech");
        let suspended = admin.patch(&path, json!({ "status": "suspended" })).await.is_ok();
        assert_eq!((suspended.string("status"), suspended.string("name")), ("suspended", "Initech"));
        let stored = rig.config.tenant(created.uuid()).await.expect("the tenants are readable");
        assert_eq!(stored.map(|tenant| tenant.enabled), Some(false));
        let active = admin.patch(&path, json!({ "status": "active" })).await.is_ok();
        assert_eq!(active.string("status"), "active");
    }

    async fn tenant_names_are_checked_and_slugs_stay_unique(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        for name in ["ACME CORP", "", "  ", &"x".repeat(81)] {
            admin.create_tenant(name).await.is_invalid(&["name"]);
        }

        for (name, slug) in [("Acme Corp!", "acme-corp"), ("Acme  Corp?", "acme-corp-2"), ("!!!", "tenant")] {
            assert_eq!(admin.create_tenant(name).await.is_created().string("slug"), slug);
        }

        let unknown = format!("{TENANTS}/{}", ids::compact(ids::new_id()));
        admin.patch(&unknown, json!({ "name": "x" })).await.is_problem(ErrorCode::NotFound);
        admin.patch(&rig.acme_path(), json!({ "status": "gone" })).await.is_invalid(&["status"]);
        admin.patch(&rig.acme_path(), json!({ "name": "Globex" })).await.is_invalid(&["name"]);
        admin.patch(&rig.acme_path(), json!({ "name": "acme corp" })).await.is_ok();
    }

    async fn a_suspended_tenant_stops_its_keys_and_users(store) {
        let rig = ApiRig::new(store).await;
        let (admin, key, alice) = (rig.signed_in("root").await, rig.acme_key().await, rig.signed_in("alice").await);
        admin.patch(&rig.acme_path(), json!({ "status": "suspended" })).await.is_ok();
        key.get("/api/v1/domains").await.is_problem(ErrorCode::TenantDisabled);
        alice.get("/api/v1/domains").await.is_problem(ErrorCode::TenantDisabled);
        admin.patch(&rig.acme_path(), json!({ "status": "active" })).await.is_ok();
        key.get("/api/v1/domains").await.is_ok();
        alice.get("/api/v1/domains").await.is_ok();
    }

    async fn the_status_shows_queue_storage_certificates_and_switch(store) {
        let rig = ApiRig::new(store).await;
        rig.acme_key().await.sent(json!({ "to": ["x@gmail.test", "y@gmail.test"] })).await;
        let placeholder = self_signed::create("mx.egg.test", &PlainSecrets, rig.now()).expect("a certificate");
        rig.config.upsert_certificate(&placeholder).await.expect("the certificate is saved");
        rig.clock.advance(125 * SECOND);

        let status = rig.signed_in("root").await.get(STATUS).await.is_ok();
        assert!(!status.string("version").is_empty());
        let is_sqlite = rig.options.backend == StorageBackend::Sqlite;
        assert_eq!(status["backend"], if is_sqlite { "sqlite" } else { "postgres" });
        assert_eq!((&status["historyMode"], &status["uptimeSeconds"]), (&json!("full"), &json!(125)));
        let queue = &status["queue"];
        assert_eq!((&queue["depth"], &queue["deferred"]), (&json!(2), &json!(0)));
        assert!(queue["oldestDueAt"].is_string());
        assert_eq!(status["storage"]["healthy"], true);
        assert!(!text_of(&status["storage"]["detail"]).is_empty());
        one_with(&status["storage"]["warnings"], "code", "self_signed_certificate");
        let certificate = only(items_of(&status["certificates"]).to_vec());
        assert_eq!(certificate["source"], "self_signed");
        assert!(text_of(&certificate["subject"]).contains("mx.egg.test"));
        assert_eq!(status["switch"], json!({ "state": "none" }));
    }

    async fn the_status_shows_the_pressure_on_the_store(store) {
        let rig = ApiRig::new(store).await;
        let status = rig.signed_in("root").await.get(STATUS).await.is_ok();
        let mut pressure = status["pressure"].as_object().expect("the pressure is measured").clone();
        assert_eq!(pressure["advisory"], false);
        if rig.options.backend == StorageBackend::Sqlite {
            let commit = pressure.remove("commitP99Ms").and_then(|time| time.as_f64());
            assert!(commit.is_some_and(|time| time >= 0.0));
            let expected = json!({
                "writerQueueDepth": 0,
                "writerQueueOverThresholdSeconds": 0,
                "advisory": false,
                "queueDepthThreshold": 1000,
                "queueThresholdSeconds": 300,
                "commitP99ThresholdMs": 100.0,
            });
            assert_eq!(Value::Object(pressure), expected);
        } else {
            let options = &rig.options.postgres;
            assert_eq!(pressure["poolWindowSeconds"], options.pressure_window.as_secs());
            assert_eq!(pressure["poolWaitingPercentThreshold"], options.pressure_waiting_percent);
            assert!(!pressure.contains_key("writerQueueDepth"));
        }
    }

    async fn maintenance_runs_in_the_background_and_reports_its_jobs(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let before = json!({
            "running": false,
            "startedAt": null,
            "finishedAt": null,
            "error": null,
            "reports": [],
        });
        assert_eq!(admin.get(MAINTENANCE).await.is_ok().json, before);
        let started = admin.post_nothing(&format!("{MAINTENANCE}/run")).await.is_accepted();
        assert_eq!(started.json, json!({ "status": "started" }));
        eventually("the maintenance has run", async || {
            admin.get(MAINTENANCE).await.is_ok()["running"] == false
        }).await;

        let state = admin.get(MAINTENANCE).await.is_ok();
        assert!(state["startedAt"].is_string() && state["finishedAt"].is_string());
        assert!(state["error"].is_null());
        let jobs = texts_of(items_of(&state["reports"]), "job");
        assert!(!jobs.is_empty() && jobs.iter().all(|job| !job.is_empty()));
    }

    async fn bounce_keys_are_listed_without_their_secret(store) {
        let rig = ApiRig::with_bounce_key(store).await;
        let created_at = timestamps::iso_milliseconds(rig.now());
        let expected = json!([{
            "keyId": 1,
            "state": "signing",
            "createdAt": created_at,
            "activatesAt": "1970-01-01T00:00:00.000Z",
            "retiredAt": null,
        }]);
        assert_eq!(rig.signed_in("root").await.get(BOUNCE_KEYS).await.is_ok().json, expected);
    }

    async fn a_rotation_revokes_the_old_bounce_keys_at_once(store) {
        let rig = ApiRig::with_bounce_key(store).await;
        let admin = rig.signed_in("root").await;
        let signed = rig.stored_bounce_tokens().await.local_part(rig.acme.id, ids::new_id(), rig.now(), None);
        let rotated = admin.post(ROTATE, json!({})).await.is_ok();
        let expected = json!({
            "keyId": 2,
            "signsFrom": timestamps::iso_milliseconds(rig.now()),
            "retiredKeyIds": [],
            "deletedKeyIds": [1],
            "otherReplicasBy": timestamps::iso_milliseconds(rig.now() + RELOAD_INTERVAL),
        });
        assert_eq!(rotated.json, expected);
        assert_eq!(rig.stored_bounce_tokens().await.decode(&signed, rig.now(), 14 * DAY), None);
        let key = only(items_of(&admin.get(BOUNCE_KEYS).await.is_ok().json).to_vec());
        assert_eq!((&key["keyId"], &key["state"]), (&json!(2), &json!("signing")));
    }

    async fn retired_bounce_keys_still_verify_what_they_signed(store) {
        let rig = ApiRig::with_bounce_key(store).await;
        let admin = rig.signed_in("root").await;
        let signed = rig.stored_bounce_tokens().await.local_part(rig.acme.id, ids::new_id(), rig.now(), None);
        let rotated = admin.post(ROTATE, json!({ "oldKeys": "retire" })).await.is_ok();
        assert_eq!((&rotated["retiredKeyIds"], &rotated["deletedKeyIds"]), (&json!([1]), &json!([])));
        assert!(rig.stored_bounce_tokens().await.decode(&signed, rig.now(), 14 * DAY).is_some());
        let list = admin.get(BOUNCE_KEYS).await.is_ok();
        assert_eq!(texts_of(items_of(&list.json), "state"), ["retired", "signing"]);
        assert!(list.json[0]["retiredAt"].is_string());
    }

    async fn an_unknown_treatment_of_old_bounce_keys_changes_nothing(store) {
        let rig = ApiRig::with_bounce_key(store).await;
        let admin = rig.signed_in("root").await;
        admin.post(ROTATE, json!({ "oldKeys": "delete" })).await.is_invalid(&["oldKeys"]);
        assert_eq!(rig.bounce_key_ids().await, [1]);
    }

    async fn bounce_keys_stay_while_a_switch_holds_the_store(store) {
        let rig = ApiRig::with_bounce_key(store).await;
        let admin = rig.signed_in("root").await;
        for (role, stage) in
            [(SwitchRole::Source, SwitchStage::Fenced), (SwitchRole::Target, SwitchStage::Importing)]
        {
            rig.is_being_switched(role, stage).await;
            admin.post(ROTATE, json!({})).await.is_problem(ErrorCode::Conflict);
            assert_eq!(rig.bounce_key_ids().await, [1]);
        }

        rig.is_being_switched(SwitchRole::Source, SwitchStage::Draining).await;
        admin.post(ROTATE, json!({})).await.is_ok();
        assert_eq!(rig.bounce_key_ids().await, [2]);
    }

    async fn administration_is_for_administrators(store) {
        let rig = ApiRig::with_bounce_key(store).await;
        let (alice, key, nobody) = (rig.signed_in("alice").await, rig.acme_key().await, rig.anonymous());
        for path in [TENANTS, STATUS, MAINTENANCE, BOUNCE_KEYS] {
            alice.get(path).await.is_problem(ErrorCode::Forbidden);
            key.get(path).await.is_problem(ErrorCode::Forbidden);
            nobody.get(path).await.is_problem(ErrorCode::Unauthorized);
        }

        alice.post(ROTATE, json!({})).await.is_problem(ErrorCode::Forbidden);
        nobody.post(ROTATE, json!({})).await.is_problem(ErrorCode::Unauthorized);
        alice.create_tenant("Mine").await.is_problem(ErrorCode::Forbidden);
        assert_eq!(rig.bounce_key_ids().await, [1]);
        assert_eq!(rig.config.tenants().await.expect("the tenants are readable").len(), 2);
    }
}
