use std::sync::{Arc, Mutex, PoisonError};

use eggmail_core::BoxFuture;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::storage_switch::{
    CutoverPatch, Preflight, PreflightCheck, PreflightCounts, PreflightEstimate, StorageSwitch, SwitchDirection,
    SwitchError, SwitchMode, SwitchProgress, SwitchRequest, SwitchResult, SwitchStatus, SwitchTarget, Verification,
    VerifiedTable,
};
use eggmail_storage::StorageBackend;
use serde_json::{Value, json};

use crate::api_rig::{ApiRig, ApiSetup};
use crate::stores::TestStore;

const SWITCH: &str = "/api/v1/admin/storage/switch";
const PASSPHRASE: &str = "twelve chars!";
const PATCH: &str = "Storage__Backend=Postgres\n";
const STEPS: [&str; 4] = ["confirm", "activate", "rollback", "finalize"];

#[derive(Default)]
pub(crate) struct RecordingSwitch {
    requests: Mutex<Vec<SwitchRequest>>,
    passphrases: Mutex<Vec<String>>,
    refusal: Mutex<Option<fn() -> SwitchError>>,
}

impl RecordingSwitch {
    fn refuse_with(&self, refusal: fn() -> SwitchError) {
        *self.refusal.lock().unwrap_or_else(PoisonError::into_inner) = Some(refusal);
    }

    fn checked<T>(&self, answer: T) -> SwitchResult<T> {
        let refusal = *self.refusal.lock().unwrap_or_else(PoisonError::into_inner);
        refusal.map_or(Ok(answer), |refusal| Err(refusal()))
    }

    fn step(&self, state: &str) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        let now = || Some("2026-10-12T12:30:00.000Z".to_owned());
        let status = SwitchStatus {
            switch_id: Some("c0000000000070008000000000000003".to_owned()),
            direction: Some(SwitchDirection { from: "sqlite", to: "postgres" }),
            mode: Some("quiesce"),
            include: Some(vec!["queue", "history"]),
            progress: Some(SwitchProgress {
                phase: "done".to_owned(),
                percent: 100,
                rows_done: Some(10),
                rows_total: Some(10),
            }),
            verify_report: Some(Verification {
                ok: true,
                tables: vec![VerifiedTable { table: "config.tenants".to_owned(), expected: 2, actual: 2 }],
                checksums_ok: true,
                checked_at: now(),
            }),
            cutover_patch: Some(CutoverPatch { kind: "patch", text: PATCH.to_owned() }),
            orchestrator_managed: true,
            started_at: now(),
            updated_at: now(),
            ..SwitchStatus::in_state(state)
        };
        let answer = self.checked(status);
        Box::pin(async move { answer })
    }

    fn requests(&self) -> Vec<SwitchRequest> {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn record(&self, request: SwitchRequest) {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).push(request);
    }
}

impl StorageSwitch for RecordingSwitch {
    fn preflight(&self, request: SwitchRequest) -> BoxFuture<'_, SwitchResult<Preflight>> {
        self.record(request);
        let answer = self.checked(Preflight {
            ok: true,
            checks: vec![PreflightCheck {
                name: "Target reachable".to_owned(),
                ok: true,
                message: "ok".to_owned(),
                severity: "info",
            }],
            counts: PreflightCounts { queued_messages: 1, history_rows: 2, history_bytes: 3, stats_rows: 4 },
            estimate: Some(PreflightEstimate { seconds: Some(60), bytes: Some(1000), unverified: true }),
            not_carried: vec!["secrets stay".to_owned()],
            orchestrator_managed: false,
        });
        Box::pin(async move { answer })
    }

    fn start(&self, request: SwitchRequest, export_passphrase: String) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.record(request);
        self.passphrases.lock().unwrap_or_else(PoisonError::into_inner).push(export_passphrase);
        self.step("exporting")
    }

    fn status(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.step("verified")
    }

    fn confirm(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.step("confirmed")
    }

    fn activate(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.step("active")
    }

    fn roll_back(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.step("rolled_back")
    }

    fn finalize(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        self.step("finalized")
    }
}

pub(crate) struct Destination {
    pub(crate) name: &'static str,
    pub(crate) body: Value,
    target: SwitchTarget,
    missing_field: &'static str,
}

pub(crate) fn destination_of(store: &TestStore) -> Destination {
    if store.options.backend == StorageBackend::Sqlite {
        Destination {
            name: "postgres",
            body: json!({ "host": "db.internal", "database": "egg" }),
            target: SwitchTarget::Postgres { host: "db.internal".to_owned(), port: None, database: "egg".to_owned() },
            missing_field: "target",
        }
    } else {
        Destination {
            name: "sqlite",
            body: json!({ "path": "/data2" }),
            target: SwitchTarget::Sqlite { directory: "/data2".to_owned() },
            missing_field: "target.path",
        }
    }
}

fn request_to(to: &Destination, mode: &str, include: &[&str]) -> Value {
    json!({ "to": to.name, "target": to.body, "include": include, "mode": mode })
}

fn start_to(to: &Destination, mode: &str, include: &[&str]) -> Value {
    let mut request = request_to(to, mode, include);
    request["exportPassphrase"] = json!(PASSPHRASE);
    request["confirmation"] = json!(format!("switch to {}", to.name));
    request
}

fn path(step: &str) -> String {
    format!("{SWITCH}/{step}")
}

async fn with_recording_switch(store: TestStore) -> (ApiRig, Arc<RecordingSwitch>) {
    let switch = Arc::new(RecordingSwitch::default());
    let setup = ApiSetup { storage_switch: switch.clone(), ..ApiSetup::default() };
    (ApiRig::with(store, setup).await, switch)
}

on_both_stores! {
    async fn a_server_that_cannot_switch_says_so(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let status = admin.get(SWITCH).await.is_ok();
        assert_eq!((&status["state"], &status["available"]), (&json!("none"), &json!(false)));
        let to = destination_of(&rig);
        let preflight = admin.post(&path("preflight"), request_to(&to, "drain", &["history"])).await;
        preflight.is_problem(ErrorCode::NotReady);
        let start = admin.post(&path("start"), start_to(&to, "drain", &["history"])).await;
        start.is_problem(ErrorCode::NotReady);
        for step in STEPS {
            admin.post_nothing(&path(step)).await.is_problem(ErrorCode::NotReady);
        }
    }

    async fn a_request_is_checked_before_it_reaches_the_switch(store) {
        let (rig, switch) = with_recording_switch(store).await;
        let admin = rig.signed_in("root").await;
        let to = destination_of(&rig);
        let current = if to.name == "sqlite" { "postgres" } else { "sqlite" };
        let everything_wrong =
            json!({ "to": "oracle", "target": {}, "include": ["everything"], "mode": "fast" });
        let preflights = [
            (everything_wrong, vec!["to", "mode", "include"]),
            (json!({ "to": to.name, "target": {}, "include": [], "mode": "drain" }), vec![to.missing_field]),
            (json!({ "to": to.name, "include": [], "mode": "drain" }), vec!["target"]),
            (request_to(&to, "drain", &["queue"]), vec!["include"]),
            (
                json!({
                    "to": current,
                    "target": { "connectionName": "pg", "path": "/data2" },
                    "include": ["history"],
                    "mode": "drain",
                }),
                vec!["to"],
            ),
        ];
        for (body, fields) in preflights {
            admin.post(&path("preflight"), body).await.is_invalid(&fields);
        }

        let mut careless = start_to(&to, "drain", &["history"]);
        careless["exportPassphrase"] = json!("short");
        careless["confirmation"] = json!("yes");
        let refused = admin.post(&path("start"), careless).await;
        refused.is_invalid(&["exportPassphrase", "confirmation"]);
        assert!(switch.requests().is_empty());
    }

    async fn the_switch_is_driven_through_its_endpoints(store) {
        let (rig, switch) = with_recording_switch(store).await;
        let admin = rig.signed_in("root").await;
        let to = destination_of(&rig);
        let request = request_to(&to, "quiesce", &["queue", "history"]);
        let preflight = admin.post(&path("preflight"), request).await.is_ok();
        let expected = json!({
            "ok": true,
            "checks": [{ "name": "Target reachable", "ok": true, "message": "ok", "severity": "info" }],
            "counts": { "queuedMessages": 1, "historyRows": 2, "historyBytes": 3, "statsRows": 4 },
            "estimate": { "seconds": 60, "bytes": 1000, "unverified": true },
            "notCarried": ["secrets stay"],
            "orchestratorManaged": false,
        });
        assert_eq!(preflight.json, expected);

        let start = start_to(&to, "quiesce", &["queue", "history"]);
        let started = admin.post(&path("start"), start).await.is_accepted();
        let expected = json!({
            "state": "exporting",
            "switchId": "c0000000000070008000000000000003",
            "direction": { "from": "sqlite", "to": "postgres" },
            "mode": "quiesce",
            "include": ["queue", "history"],
            "progress": { "phase": "done", "percent": 100, "rowsDone": 10, "rowsTotal": 10 },
            "verifyReport": {
                "ok": true,
                "tables": [{ "table": "config.tenants", "expected": 2, "actual": 2 }],
                "checksumsOk": true,
                "checkedAt": "2026-10-12T12:30:00.000Z",
            },
            "cutoverPatch": { "kind": "patch", "text": PATCH },
            "orchestratorManaged": true,
            "startedAt": "2026-10-12T12:30:00.000Z",
            "updatedAt": "2026-10-12T12:30:00.000Z",
            "error": null,
            "available": true,
        });
        assert_eq!(started.json, expected);
        assert!(!started.text().contains(PASSPHRASE));

        let request = SwitchRequest {
            target: to.target,
            mode: SwitchMode::Quiesce,
            includes_queue: true,
            includes_history: true,
        };
        assert_eq!(switch.requests(), [request.clone(), request]);
        assert_eq!(*switch.passphrases.lock().unwrap_or_else(PoisonError::into_inner), [PASSPHRASE]);
        for (step, state) in STEPS.into_iter().zip(["confirmed", "active", "rolled_back", "finalized"]) {
            assert_eq!(admin.post_nothing(&path(step)).await.is_ok()["state"], state);
        }

        assert_eq!(admin.get(SWITCH).await.is_ok()["state"], "verified");
        let server = admin.get("/api/v1/admin/status").await.is_ok();
        assert_eq!(server["switch"]["state"], "verified");
    }

    async fn refusals_of_the_switch_become_problems(store) {
        let (rig, switch) = with_recording_switch(store).await;
        let admin = rig.signed_in("root").await;
        switch.refuse_with(|| SwitchError::WrongState("The switch is exporting.".to_owned()));
        let conflict = admin.post_nothing(&path("activate")).await.is_problem(ErrorCode::Conflict);
        assert_eq!(conflict["detail"], "The switch is exporting.");

        switch.refuse_with(|| SwitchError::Invalid {
            field: Some("target.connectionName"),
            problem: "No such connection.".to_owned(),
        });
        let request = request_to(&destination_of(&rig), "drain", &["history"]);
        admin.post(&path("preflight"), request).await.is_invalid(&["target.connectionName"]);

        switch.refuse_with(|| SwitchError::NotReady("The target does not answer.".to_owned()));
        admin.get(SWITCH).await.is_problem(ErrorCode::NotReady);
    }

    async fn switching_is_for_administrators(store) {
        let (rig, switch) = with_recording_switch(store).await;
        let to = destination_of(&rig);
        let (alice, key) = (rig.signed_in("alice").await, rig.acme_key().await);
        for client in [&alice, &key] {
            client.get(SWITCH).await.is_problem(ErrorCode::Forbidden);
            let request = request_to(&to, "drain", &["history"]);
            client.post(&path("preflight"), request).await.is_problem(ErrorCode::Forbidden);
            let start = start_to(&to, "drain", &["history"]);
            client.post(&path("start"), start).await.is_problem(ErrorCode::Forbidden);
            for step in STEPS {
                client.post_nothing(&path(step)).await.is_problem(ErrorCode::Forbidden);
            }
        }

        rig.anonymous().get(SWITCH).await.is_problem(ErrorCode::Unauthorized);
        assert!(switch.requests().is_empty());
    }
}
