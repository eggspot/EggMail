use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{NullLog, SecretProtector as _, SecretPurpose, ids};
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::settings::layers::BOOTSTRAP_FILE_NAME;
use eggmail_server::startup::data_directory::DataDirectoryLock;
use eggmail_server::startup::gate;
use eggmail_server::storage_switch::{
    Preflight, StorageSwitch as _, SwitchError, SwitchMode, SwitchRequest, SwitchResult, SwitchStatus, SwitchTarget,
};
use eggmail_server::switching::backend_switch::{BackendSwitch, BackendSwitchServices};
use eggmail_storage::records::{DkimKey, SwitchRole, SwitchStage};
use eggmail_storage::{Storage, StorageBackend, StorageEnvironment};
use eggmail_storage_portability::{OfflineHost, SwitchEndpoint};
use eggmail_testkit::PlainSecrets;
use serde_json::{Value, json};

use crate::api_rig::{ApiRig, ApiSetup};
use crate::intake_rig::{accepted, submission, submitter};
use crate::settings_rig::{Deployment, valid};
use crate::stores::{START, TestStore, only};

const PASSPHRASE: &str = "correct horse battery";
const PRIVATE_KEY: &[u8] = b"dkim-private-key";
const SWITCH: &str = "/api/v1/admin/storage/switch";
const TIME_BETWEEN_QUESTIONS: Duration = Duration::from_millis(50);

struct SwitchRig {
    store: TestStore,
    deployment: Deployment,
    switch: Arc<BackendSwitch>,
}

impl SwitchRig {
    async fn new(store: TestStore) -> Self {
        Self::deployed_with(store, &[]).await
    }

    async fn deployed_with(store: TestStore, pointer: &[&str]) -> Self {
        fill(&store).await;
        Self::around(store, pointer)
    }

    fn around(store: TestStore, pointer: &[&str]) -> Self {
        let bundles = format!("--Switch:BundleDirectory={}", store.directory().join("bundles").display());
        let arguments = [&[bundles.as_str(), "--Switch:QuiesceTimeoutSeconds=1"][..], pointer].concat();
        let deployment = Deployment::new().with_arguments(&arguments);
        let switch = Arc::new(switch_of(Arc::clone(&store.storage), &store, &deployment));
        Self { store, deployment, switch }
    }

    fn request_to(&self, directory: &str, mode: SwitchMode) -> SwitchRequest {
        SwitchRequest {
            target: SwitchTarget::Sqlite { directory: text_of(&self.store.directory().join(directory)) },
            mode,
            includes_queue: mode == SwitchMode::Quiesce,
            includes_history: true,
        }
    }

    async fn preflight(&self, directory: &str) -> Preflight {
        let request = self.request_to(directory, SwitchMode::Quiesce);
        self.switch.preflight(request).await.expect("the target is checked")
    }

    async fn start(&self, directory: &str, mode: SwitchMode) -> SwitchResult<SwitchStatus> {
        self.switch.start(self.request_to(directory, mode), PASSPHRASE.to_owned()).await
    }

    async fn status(&self) -> SwitchStatus {
        self.switch.status().await.expect("the status is readable")
    }

    async fn until(&self, state: &str) -> SwitchStatus {
        loop {
            let status = self.status().await;
            if status.state == state {
                return status;
            }

            assert_ne!(status.state, "failed", "{:?}", status.error);
            tokio::time::sleep(TIME_BETWEEN_QUESTIONS).await;
        }
    }

    async fn accept_a_message(&self) -> bool {
        let tenant = only(self.store.config.tenants().await.expect("the tenants are readable"));
        let message = "From: a@example.com\r\nSubject: again\r\n\r\nbody\r\n";
        submitter(&self.store).submit(submission(&tenant, message, &["c@example.org"])).await.is_ok()
    }
}

fn text_of(path: &Path) -> String {
    path.to_str().expect("the path is text").to_owned()
}

async fn fill(store: &TestStore) {
    let tenant = store.add_sending_tenant("acme", "example.com").await;
    let domain = only(store.config.domains(Some(tenant.id)).await.expect("the domains are readable"));
    let key = DkimKey {
        id: ids::new_id(),
        domain_id: domain.id,
        selector: "egg1".to_owned(),
        private_key_protected: PlainSecrets.protect(PRIVATE_KEY, SecretPurpose::DkimKey).expect("it is sealed"),
        public_key_base64: "PUB".to_owned(),
        created_at: START,
        active: true,
        retired_at: None,
    };
    store.config.add_dkim_key(&key).await.expect("the key is saved");
    let message = "From: a@example.com\r\nSubject: x\r\n\r\nbody\r\n";
    accepted(submitter(store).submit(submission(&tenant, message, &["b@example.org"])).await);
}

fn switch_of(storage: Arc<Storage>, store: &TestStore, deployment: &Deployment) -> BackendSwitch {
    let settings = deployment.load();
    assert!(settings.is_valid(), "{:?}", settings.problems);
    BackendSwitch::new(BackendSwitchServices {
        source: SwitchEndpoint { storage, secrets: Arc::new(PlainSecrets), keys_protected_at_rest: false },
        settings: Arc::new(settings),
        bootstrap_file: deployment.directory().join(BOOTSTRAP_FILE_NAME),
        host: Arc::new(OfflineHost),
        environment: environment_of(store),
    })
}

fn environment_of(store: &TestStore) -> StorageEnvironment {
    StorageEnvironment { clock: store.clock.clone(), log: store.log.clone(), ..StorageEnvironment::default() }
}

async fn open_at(directory: &Path, environment: StorageEnvironment) -> Storage {
    let options = valid(&[("Sqlite:DataDirectory", &text_of(directory))]).storage;
    Storage::open(options, environment).await.expect("the store opens")
}

async fn make_busy(store: &TestStore, directory: &str) {
    let busy = open_at(&store.directory().join(directory), environment_of(store)).await;
    let tenant = only(store.config.tenants().await.expect("the tenants are readable"));
    busy.config.upsert_tenant(&tenant).await.expect("the tenant is saved");
    busy.close().await;
}

#[track_caller]
fn assert_wrong_state(result: SwitchResult<SwitchStatus>, part: &str) {
    match result {
        Err(SwitchError::WrongState(problem)) => assert!(problem.contains(part), "{problem}"),
        other => panic!("{other:?}"),
    }
}

on_both_stores! {
    async fn a_preflight_reports_the_checks_the_counts_and_what_stays_behind(store) {
        let rig = SwitchRig::new(store).await;
        let answer = rig.preflight("target").await;
        assert!(answer.ok, "{:?}", answer.checks);
        assert!(answer.checks.iter().any(|check| check.name == "target-empty" && check.ok));
        assert_eq!(answer.counts.queued_messages, 1);
        assert!(answer.counts.history_rows > 0);
        assert!(answer.estimate.is_some_and(|estimate| estimate.unverified && estimate.bytes > Some(0)));
        assert!(!answer.not_carried.is_empty());
        assert!(!answer.orchestrator_managed);

        make_busy(&rig.store, "busy").await;
        let answer = rig.preflight("busy").await;
        assert!(!answer.ok);
        assert!(answer.checks.iter().any(|check| !check.ok && check.severity == "error"), "{:?}", answer.checks);
        assert_eq!(rig.status().await.state, "none");
    }

    async fn a_switch_runs_to_its_activation_and_can_be_called_off(store) {
        let rig = SwitchRig::new(store).await;
        let source = if rig.store.options.backend == StorageBackend::Sqlite { "sqlite" } else { "postgres" };
        let started = rig.start("target", SwitchMode::Quiesce).await.expect("the switch starts");
        let direction = started.direction.expect("the direction is known");
        assert_eq!((direction.from, direction.to), (source, "sqlite"));
        assert_eq!((started.mode, started.include), (Some("quiesce"), Some(vec!["queue", "history"])));

        let verified = rig.until("verified").await;
        assert_eq!(verified.switch_id, started.switch_id);
        let state = rig.store.transfer.state().await.expect("the state is readable").expect("the switch is stored");
        assert_eq!(verified.switch_id, Some(ids::compact(state.switch_id)));
        let report = verified.verify_report.expect("the target was verified");
        assert!(report.ok && report.checksums_ok, "{report:?}");
        let keys = report.tables.iter().find(|table| table.table == "dkim_key").expect("the keys were compared");
        assert_eq!((keys.expected, keys.actual), (1, 1));
        assert!(!rig.accept_a_message().await, "the source is closed");
        assert_wrong_state(rig.switch.activate().await, "is verified, not confirmed");
        assert_wrong_state(rig.start("other", SwitchMode::Quiesce).await, "already in progress");

        assert_eq!(rig.switch.confirm().await.expect("the target is confirmed").state, "confirmed");
        assert_wrong_state(rig.switch.confirm().await, "is confirmed, not verified");
        let active = rig.switch.activate().await.expect("the pointer moves");
        assert_eq!((active.state.as_str(), active.orchestrator_managed), ("active", false));
        assert_eq!(active.cutover_patch.expect("the file is named").kind, "bootstrap");
        let pointer = rig.deployment.settings().storage.sqlite.data_directory;
        assert_eq!(pointer, rig.store.directory().join("target"));
        assert_wrong_state(rig.switch.finalize().await, "only possible once the application runs on the new backend");

        let called_off = rig.switch.roll_back().await.expect("the switch is called off");
        assert_eq!((called_off.state.as_str(), called_off.error), ("rolled_back", None));
        assert!(!rig.deployment.directory().join(BOOTSTRAP_FILE_NAME).exists());
        assert_eq!(rig.store.claim_deliveries().await.len(), 1);
        assert!(rig.accept_a_message().await, "the source accepts mail again");
        assert_wrong_state(rig.switch.roll_back().await, "is rolled_back");

        let again = rig.start("second", SwitchMode::Quiesce).await.expect("another switch starts");
        assert_ne!(again.switch_id, started.switch_id);
        rig.until("verified").await;
        rig.switch.stop().await;
    }

    async fn steps_without_a_switch_and_unusable_targets_are_refused(store) {
        let rig = SwitchRig::new(store).await;
        assert_wrong_state(rig.switch.confirm().await, "no backend switch is in progress");
        assert_wrong_state(rig.switch.activate().await, "no backend switch is in progress");
        assert_wrong_state(rig.switch.roll_back().await, "mta migrate-storage rollback");
        assert_wrong_state(rig.switch.finalize().await, "not running on the target");

        make_busy(&rig.store, "busy").await;
        let refused = rig.start("busy", SwitchMode::Quiesce).await;
        assert!(matches!(refused, Err(SwitchError::Invalid { field: Some("target"), .. })), "{refused:?}");
        let used = rig.store.directory().join("used");
        let _server = DataDirectoryLock::acquire(&used).expect("nobody owns it");
        let refused = rig.start("used", SwitchMode::Quiesce).await;
        assert!(matches!(refused, Err(SwitchError::NotReady(_))), "{refused:?}");
        assert_eq!(rig.status().await.state, "none");
        assert!(rig.accept_a_message().await);
    }

    async fn a_drain_waits_until_the_queue_is_empty(store) {
        let rig = SwitchRig::new(store).await;
        rig.start("target", SwitchMode::Drain).await.expect("the switch starts");
        loop {
            let state = rig.store.transfer.state().await.expect("the state is readable");
            if state.is_some_and(|state| state.stage == SwitchStage::Draining) {
                break;
            }

            tokio::time::sleep(TIME_BETWEEN_QUESTIONS).await;
        }

        assert_eq!(rig.status().await.state, "draining");
        rig.store.deliver_everything(rig.store.now()).await;
        assert_eq!(rig.until("verified").await.mode, Some("drain"));
        rig.switch.stop().await;
    }

    async fn a_pointer_of_the_deployment_is_told_from_the_first_answer_on(store) {
        let rig = SwitchRig::deployed_with(store, &["--Sqlite:DataDirectory=/data"]).await;
        assert!(rig.preflight("target").await.orchestrator_managed);
        let started = rig.start("target", SwitchMode::Quiesce).await.expect("the switch starts");
        assert!(started.orchestrator_managed);
        let verified = rig.until("verified").await;
        assert!(verified.orchestrator_managed && verified.cutover_patch.is_none());
        rig.switch.confirm().await.expect("the target is confirmed");
        let active = rig.switch.activate().await.expect("the patch is written");
        let patch = active.cutover_patch.expect("the patch is shown");
        assert_eq!(patch.kind, "patch");
        assert!(patch.text.contains("Sqlite__DataDirectory="), "{}", patch.text);
        assert!(!rig.deployment.directory().join(BOOTSTRAP_FILE_NAME).exists());
        rig.switch.stop().await;
    }

    async fn after_a_restart_the_stored_state_is_shown(store) {
        let rig = SwitchRig::new(store).await;
        let started = rig.start("target", SwitchMode::Quiesce).await.expect("the switch starts");
        rig.until("verified").await;
        rig.switch.stop().await;

        let restarted = switch_of(Arc::clone(&rig.store.storage), &rig.store, &rig.deployment);
        let status = restarted.status().await.expect("the status is readable");
        assert_eq!((status.state.as_str(), &status.switch_id), ("fenced", &started.switch_id));
        assert_wrong_state(restarted.roll_back().await, "After a restart use");

        let target = Arc::new(open_at(&rig.store.directory().join("target"), environment_of(&rig.store)).await);
        let on_target = switch_of(Arc::clone(&target), &rig.store, &rig.deployment);
        let status = on_target.status().await.expect("the status is readable");
        let direction = status.direction.expect("the direction is known");
        assert_eq!((status.state.as_str(), direction.from, direction.to), ("verified", "postgres", "sqlite"));
        target.close().await;
    }
}

on_postgres_store! {
    async fn the_former_source_is_finalized_from_the_new_backend(store) {
        let rig = SwitchRig::new(store).await;
        rig.start("target", SwitchMode::Quiesce).await.expect("the switch starts");
        rig.until("verified").await;
        rig.switch.confirm().await.expect("the target is confirmed");
        rig.switch.activate().await.expect("the pointer moves");
        rig.switch.stop().await;

        let target = Arc::new(open_at(&rig.store.directory().join("target"), environment_of(&rig.store)).await);
        let start = gate::decide(&target.transfer, &*rig.store.clock, &NullLog).await.expect("the gate decides");
        assert!(start.has_activated_target);
        let undescribed = switch_of(Arc::clone(&target), &rig.store, &rig.deployment).finalize().await;
        assert!(matches!(undescribed, Err(SwitchError::NotReady(_))), "{undescribed:?}");

        let database = rig.store.database.as_ref().expect("the source is PostgreSQL").connection_string();
        let connection = |name: &str| format!("--SwitchSource:Storage:Postgres:{name}ConnectionString={database}");
        let (runtime, owner) = (connection("Runtime"), connection("Owner"));
        let deployment = Deployment::new().with_arguments(&[&runtime, &owner]);
        let switch = switch_of(Arc::clone(&target), &rig.store, &deployment);
        let finalized = switch.finalize().await.expect("the former source is finalized");
        assert_eq!(finalized.state, "finalized");
        let state = rig.store.transfer.state().await.expect("the state is readable").expect("it stays");
        assert_eq!((state.role, state.stage), (SwitchRole::Source, SwitchStage::Finalized));
        assert_eq!(switch.status().await.expect("the status is readable").state, "active");
        target.close().await;
    }

    async fn a_switch_is_driven_through_the_api(store) {
        let SwitchRig { store, deployment, switch } = SwitchRig::around(store, &[]);
        let target = store.directory().join("target");
        let setup = ApiSetup { storage_switch: switch.clone(), ..ApiSetup::default() };
        let api = ApiRig::with(store, setup).await;
        let admin = api.signed_in("root").await;
        let start = json!({
            "to": "sqlite",
            "target": { "path": text_of(&target) },
            "include": ["queue", "history"],
            "mode": "quiesce",
            "exportPassphrase": PASSPHRASE,
            "confirmation": "switch to sqlite",
        });
        let started = admin.post(&format!("{SWITCH}/start"), start).await.is_accepted();
        assert!(!started.text().contains(PASSPHRASE));
        let verified = loop {
            let status = admin.get(SWITCH).await.is_ok();
            assert_ne!(status["state"], "failed", "{status:?}");
            if status["state"] == "verified" {
                break status;
            }

            tokio::time::sleep(TIME_BETWEEN_QUESTIONS).await;
        };
        assert_eq!((&verified["verifyReport"]["ok"], &verified["cutoverPatch"]), (&json!(true), &Value::Null));
        api.acme_key().await.send_message(json!({})).await.is_problem(ErrorCode::NotReady);
        admin.post_nothing(&format!("{SWITCH}/activate")).await.is_problem(ErrorCode::Conflict);
        for (step, state) in [("confirm", "confirmed"), ("activate", "active"), ("rollback", "rolled_back")] {
            assert_eq!(admin.post_nothing(&format!("{SWITCH}/{step}")).await.is_ok()["state"], state);
        }

        api.acme_key().await.sent(json!({})).await;
        assert!(!deployment.directory().join(BOOTSTRAP_FILE_NAME).exists());
    }
}
