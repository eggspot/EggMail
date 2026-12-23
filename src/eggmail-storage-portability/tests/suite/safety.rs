use std::fs;

use bytes::Bytes;
use eggmail_core::{SecretProtector as _, SecretPurpose, ids};
use eggmail_storage::records::{DkimKey, SwitchRole, SwitchStage};
use eggmail_storage_portability::{
    Check, CheckStatus, ErrorKind, ImportOptions, ImportScope, PreflightReport, StartRequest, SwitchEndpoint,
    SwitchEngine, SwitchMode,
};

use crate::rig::{Pair, Place, START, assert_fails, importing, run, state, table, unobserved};
use crate::seed::{QUEUED_DELIVERIES, SECRETS, accept, dkim_key, fill, message, tenant};

const SPOOL: &str = "queue/message_spool.00001";

fn errors(report: &PreflightReport) -> Vec<&'static str> {
    report.errors().map(|check| check.name).collect()
}

async fn preflight(engine: &SwitchEngine, request: &StartRequest) -> PreflightReport {
    engine.preflight(request).await.expect("the preflight runs")
}

async fn assert_target_untouched(pair: &Pair) {
    assert!(pair.target.is_empty().await);
    assert_eq!(pair.target.stage().await, None);
}

between_stores! {
    async fn a_fenced_source_stays_closed_after_a_restart(pair) {
        fill(&pair.source).await;
        pair.confirmed(&pair.engine()).await;
        let pair = pair.reopen_source_with(|_| {}).await;
        assert!(pair.source.storage.transfer.gate().is_closed());
        assert!(pair.source.claim().await.is_empty());
        let late = message(START, &["late@example.org"], Bytes::from_static(b"x"));
        assert!(pair.source.storage.queue.accept(late).await.is_err());
        assert_eq!(pair.source.count("delivery_queue").await, QUEUED_DELIVERIES);
    }

    async fn a_target_sends_nothing_before_it_is_activated(pair) {
        fill(&pair.source).await;
        pair.confirmed(&pair.engine()).await;
        let pair = pair.reopen_target_with(|_| {}).await;
        assert!(pair.target.storage.transfer.gate().is_closed());
        assert!(pair.target.claim().await.is_empty());
        pair.target.activate().await;
        assert!(!pair.target.storage.transfer.gate().is_closed());
        assert_eq!(pair.target.claim().await.len(), QUEUED_DELIVERIES);
    }

    async fn a_rollback_empties_the_target_and_opens_the_source(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        let switch_id = pair.confirmed(&engine).await.switch_id;
        engine.activate().await.expect("the target is activated");
        let status = engine.roll_back(false).await.expect("the switch is rolled back");
        assert_eq!((status.source, status.target), (Some(SwitchStage::Active), None));
        assert!(!status.is_activated);
        assert_eq!(pair.activator.calls(), [("activate", switch_id), ("restore", switch_id)]);
        assert!(pair.host.accepts() && pair.host.dispatches());
        assert_target_untouched(&pair).await;

        accept(&pair.source, message(START, &["back@example.org"], Bytes::from_static(b"x"))).await;
        assert_eq!(pair.source.claim().await.len(), QUEUED_DELIVERIES + 1);
        let bundle = Some(pair.bundle_named("second").directory);
        let again = preflight(&engine, &StartRequest { bundle, ..pair.request(SwitchMode::Quiesce) }).await;
        assert!(again.can_proceed(), "{again:?}");
    }

    async fn a_rollback_is_refused_once_the_target_is_active(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        pair.confirmed(&engine).await;
        engine.activate().await.expect("the target is activated");
        pair.target.activate().await;
        assert_fails(engine.roll_back(false).await, ErrorKind::Refused, "already active");
        assert_eq!(pair.source.stage().await, Some(SwitchStage::Fenced));
        assert!(pair.source.storage.transfer.gate().is_closed());
        assert_eq!(pair.target.count("delivery_queue").await, QUEUED_DELIVERIES);
        assert_eq!(pair.activator.calls().len(), 1, "the settings still name the new store");
    }

    async fn a_rollback_never_empties_a_store_of_another_switch(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        pair.quiesce(&engine).await;
        pair.target.storage.config.upsert_tenant(&tenant(ids::new_id(), "Other")).await.expect("saved");
        let foreign = state(SwitchRole::Target, SwitchStage::Importing);
        pair.target.storage.transfer.set_state(&foreign).await.expect("the state is saved");
        assert_fails(engine.roll_back(false).await, ErrorKind::Refused, "a different switch");
        assert_eq!(pair.target.count("tenant").await, 1);
    }

    async fn rolling_back_only_the_source_is_an_explicit_choice(pair) {
        fill(&pair.source).await;
        let engine = pair.engine_between(Some(&pair.source), None);
        pair.quiesce(&engine).await;
        assert_fails(engine.roll_back(false).await, ErrorKind::Refused, "target store is not configured");
        assert!(pair.source.storage.transfer.gate().is_closed());
        let status = engine.roll_back(true).await.expect("the source is rolled back");
        assert_eq!(status.source, Some(SwitchStage::Active));
        assert_eq!(pair.source.claim().await.len(), QUEUED_DELIVERIES);
    }

    async fn a_damaged_bundle_is_refused_before_the_first_row(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        let directory = pair.bundle().directory;
        for path in [format!("{SPOOL}.ndjson"), format!("{SPOOL}.bodies")] {
            let path = directory.join(path);
            let original = fs::read(&path).expect("the file is readable");
            let mut damaged = original.clone();
            damaged[original.len() / 2] ^= 1;
            fs::write(&path, damaged).expect("the file is changed");
            let refused = pair.try_import(&engine, ImportScope::All).await;
            assert_fails(refused, ErrorKind::DamagedBundle, "SHA-256");
            assert_target_untouched(&pair).await;
            fs::write(&path, original).expect("the file is repaired");
        }

        fs::remove_file(directory.join("config/tenant.00001.ndjson")).expect("the file is removed");
        let refused = pair.try_import(&engine, ImportScope::All).await;
        assert_fails(refused, ErrorKind::DamagedBundle, "missing");
        assert_target_untouched(&pair).await;
    }

    async fn a_bundle_that_changed_after_the_import_is_not_verified(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        pair.import(&engine, ImportScope::All).await;
        let path = pair.bundle().directory.join("config/tenant.00001.ndjson");
        let changed = fs::read_to_string(&path).expect("the file is readable").replacen("Acme", "Evil", 1);
        fs::write(&path, changed).expect("the file is changed");
        let report = pair.verify(&engine).await;
        let is_named = |problem: &String| problem.contains("tenant.00001.ndjson") && problem.contains("SHA-256");
        assert!(report.problems.iter().any(is_named), "{:?}", report.problems);
        assert_eq!(pair.target.stage().await, Some(SwitchStage::Importing));
        assert_fails(engine.confirm().await, ErrorKind::Refused, "needs it to be Verified");
    }

    async fn a_target_that_changed_after_the_import_is_not_verified(pair) {
        let seeded = fill(&pair.source).await;
        let engine = pair.exported().await;
        pair.import(&engine, ImportScope::All).await;
        let config = &pair.target.storage.config;
        config.remove_suppression(seeded.domain.tenant_id, "gone3@example.org").await.expect("it is removed");
        let extra = DkimKey { active: false, ..dkim_key(&pair.target, seeded.domain.id, "s2", "another key") };
        config.add_dkim_key(&extra).await.expect("the key is saved");
        let report = pair.verify(&engine).await;
        for table in ["suppression: ", "dkim_key: "] {
            assert!(report.problems.iter().any(|problem| problem.starts_with(table)), "{:?}", report.problems);
        }

        assert_eq!(pair.target.stage().await, Some(SwitchStage::Importing));
    }

    async fn an_exchanged_secret_is_found_although_its_row_looks_the_same(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        pair.import(&engine, ImportScope::All).await;
        let config = &pair.target.storage.config;
        let mut endpoint = config.webhook_endpoints(None).await.expect("the endpoints are readable").remove(0);
        endpoint.secret_protected = pair.target.protect("whsec_exchanged", SecretPurpose::WebhookSecret);
        config.upsert_webhook_endpoint(&endpoint).await.expect("the endpoint is saved");
        let report = pair.verify(&engine).await;
        assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
        assert!(report.problems[0].starts_with("webhook_endpoint: the secrets"), "{:?}", report.problems);
        let checked = report.tables.iter().find(|checked| checked.table == "webhook_endpoint").expect("checked");
        assert_eq!((checked.is_checksum_equal, checked.are_secrets_equal), (true, Some(false)));
    }

    async fn no_secret_is_written_in_clear(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        let mut folders = vec![pair.bundle().directory];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).expect("the folder is readable") {
                let path = entry.expect("the entry is readable").path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }

                let content = fs::read(&path).expect("the file is readable");
                for secret in SECRETS {
                    let is_visible = content.windows(secret.len()).any(|window| window == secret.as_bytes());
                    assert!(!is_visible, "{secret} is in {}", path.display());
                }
            }
        }

        for (passphrase, kind, problem) in [
            ("not the right passphrase", ErrorKind::DamagedBundle, "wrong"),
            ("short", ErrorKind::Refused, "at least 12 characters"),
        ] {
            let mut bundle = pair.bundle();
            bundle.passphrase = passphrase.to_owned();
            let refused = engine.import(&bundle, importing(ImportScope::All), &unobserved).await;
            assert_fails(refused, kind, problem);
            assert_target_untouched(&pair).await;
        }

        pair.import(&engine, ImportScope::All).await;
        assert_eq!(pair.source.secrets().await, pair.target.secrets().await);
    }

    async fn secrets_are_protected_again_with_the_ring_of_the_target(pair) {
        let pair = pair.with_unprotected_target();
        fill(&pair.source).await;
        let engine = pair.engine();
        let request = pair.request(SwitchMode::Quiesce);
        assert_eq!(errors(&preflight(&engine, &request).await), ["key-protection"]);
        let accepted = StartRequest { accepts_unprotected_target: true, ..request };
        engine.start(&accepted, &unobserved).await.expect("the switch starts");
        pair.export(&engine).await;
        let refused = pair.try_import(&engine, ImportScope::All).await;
        assert_fails(refused, ErrorKind::Refused, "--accept-unprotected-keys");
        assert_target_untouched(&pair).await;
        let options = ImportOptions { accepts_unprotected_target: true, ..ImportOptions::default() };
        engine.import(&pair.bundle(), options, &unobserved).await.expect("the bundle is imported");
        pair.verified(&engine).await;

        let keys = table("dkim_key");
        let row = pair.target.rows(keys).await.remove(0);
        let protected = keys.secret(&row).expect("the key has a secret");
        assert!(pair.source.ring.unprotect(protected, SecretPurpose::DkimKey).is_err());
        assert!(pair.target.ring.unprotect(protected, SecretPurpose::DkimKey).is_ok());
    }

    async fn a_secret_the_source_cannot_open_stops_the_export(pair) {
        fill(&pair.source).await;
        let with_another_ring = SwitchEndpoint { secrets: pair.target.endpoint().secrets, ..pair.source.endpoint() };
        let engine = pair.engine_with(Some(with_another_ring), None);
        pair.quiesce(&engine).await;
        let failed = engine.export(&pair.bundle(), false, &unobserved).await;
        assert_fails(failed, ErrorKind::Refused, "cannot be opened with the source's key ring");
    }

    async fn mail_that_arrived_after_the_export_stops_it_every_time(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        let transfer = &pair.source.storage.transfer;
        let fence = transfer.state().await.expect("the state is readable").expect("a switch is under way");
        transfer.clear_state().await.expect("the source is open");
        transfer.state().await.expect("the state is readable");
        accept(&pair.source, message(START, &["late@example.org"], Bytes::from_static(b"x"))).await;
        transfer.set_state(&fence).await.expect("the source is closed");
        for _ in 0..2 {
            let refused = engine.export(&pair.bundle(), false, &unobserved).await;
            assert_fails(refused, ErrorKind::Refused, "the queue changed during the export");
        }
    }

    async fn a_target_that_holds_data_is_refused(pair) {
        fill(&pair.source).await;
        pair.target.storage.config.upsert_tenant(&tenant(ids::new_id(), "Existing")).await.expect("saved");
        let engine = pair.engine();
        let request = pair.request(SwitchMode::Quiesce);
        let report = preflight(&engine, &request).await;
        assert_eq!(errors(&report), ["target-empty"]);
        assert!(report.errors().all(|check| check.message.contains("tenant")));
        let refused = engine.start(&request, &unobserved).await.expect_err("the switch does not start");
        assert_eq!(refused.preflight().map(errors), Some(vec!["target-empty"]));
        assert_eq!(pair.source.stage().await, None);
        assert!(pair.host.accepts());

        let exporter = pair.engine_between(Some(&pair.source), None);
        pair.quiesce(&exporter).await;
        pair.export(&exporter).await;
        let refused = pair.try_import(&engine, ImportScope::All).await;
        assert_fails(refused, ErrorKind::Refused, "not empty (tenant)");
        assert_eq!(pair.target.count("tenant").await, 1);
    }

    async fn the_preflight_names_every_other_problem(pair) {
        let pair = pair.reopen_target_with(|options| options.retention.metadata_days = 14).await;
        fill(&pair.source).await;
        let engine = pair.engine();
        let directory = pair.bundle().directory;
        fs::create_dir(&directory).expect("the folder is created");
        fs::write(directory.join("leftover.txt"), "x").expect("a file is written");
        let passphrase = Some("short".to_owned());
        let request = StartRequest { passphrase, ..pair.request(SwitchMode::Quiesce) };
        let report = preflight(&engine, &request).await;
        assert_eq!(errors(&report), ["bundle", "passphrase"]);
        let settings = report.checks.iter().find(|check| check.name == "effective-settings").expect("it is checked");
        assert_eq!(settings.status, CheckStatus::Warning);
        assert!(settings.message.contains("Retention:MetadataDays 30 to 14"), "{}", settings.message);
        assert!(report.not_carried.iter().any(|text| text.contains("key ring")));

        let foreign = state(SwitchRole::Target, SwitchStage::Importing);
        pair.target.storage.transfer.set_state(&foreign).await.expect("the state is saved");
        let request = StartRequest::default();
        assert_eq!(errors(&preflight(&engine, &request).await), ["target-state"]);
        let backwards = pair.engine_between(Some(&pair.target), Some(&pair.source));
        assert_eq!(errors(&preflight(&backwards, &request).await), ["source-state", "target-empty"]);
    }

    async fn every_step_needs_the_one_before_it(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        let refused = engine.export(&pair.bundle(), false, &unobserved).await;
        assert_fails(refused, ErrorKind::Refused, "not part of a switch");
        assert_fails(engine.confirm().await, ErrorKind::Refused, "needs it to be Verified");
        assert_fails(engine.activate().await, ErrorKind::Refused, "needs it to be Confirmed");
        assert_fails(engine.finalize(false, None).await, ErrorKind::Refused, "needs it to be Fenced");
        assert_fails(engine.roll_back(false).await, ErrorKind::Refused, "nothing to roll back");
        let refused = engine.verify(&pair.bundle(), &unobserved).await;
        assert_fails(refused, ErrorKind::Refused, "not part of a switch");

        pair.quiesce(&engine).await;
        pair.export(&engine).await;
        let refused = pair.try_import(&engine, ImportScope::HistoryOnly).await;
        assert_fails(refused, ErrorKind::Refused, "there is none");
        pair.import(&engine, ImportScope::All).await;
        pair.verified(&engine).await;
        engine.confirm().await.expect("the target is confirmed");
        assert_fails(engine.finalize(false, None).await, ErrorKind::Refused, "The target is Confirmed");
        pair.target.activate().await;
        let refused = pair.try_import(&engine, ImportScope::All).await;
        assert_fails(refused, ErrorKind::Refused, "already active");
    }

    async fn a_bundle_of_another_switch_is_refused(pair) {
        fill(&pair.source).await;
        let engine = pair.exported().await;
        pair.import(&engine, ImportScope::All).await;
        let other = pair.another_store("other").await;
        fill(&other).await;
        let another = pair.engine_between(Some(&other), None);
        pair.quiesce_into(&another, "other-bundle").await;
        assert_fails(
            another.export(&pair.bundle(), false, &unobserved).await,
            ErrorKind::Refused,
            "a bundle of another switch",
        );
        let bundle = pair.bundle_named("other-bundle");
        another.export(&bundle, false, &unobserved).await.expect("the bundle is exported");
        let refused = engine.import(&bundle, importing(ImportScope::All), &unobserved).await;
        assert_fails(refused, ErrorKind::Refused, "already belongs to switch");
        assert_fails(engine.verify(&bundle, &unobserved).await, ErrorKind::Refused, "the target belongs to switch");
        other.storage.close().await;
    }

    async fn the_log_tells_what_happened(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        let switch_id = pair.confirmed(&engine).await.switch_id;
        engine.roll_back(false).await.expect("the switch is rolled back");
        let entries = pair.log.entries();
        let messages: Vec<&str> = entries.iter().map(|entry| entry.message.as_str()).collect();
        for expected in [
            "export started".to_owned(),
            "export finished".to_owned(),
            format!("source fenced for backend switch {switch_id}"),
            "the target's imported data was discarded".to_owned(),
            format!("switch {switch_id} rolled back"),
        ] {
            assert!(messages.iter().any(|message| message.starts_with(&expected)), "{expected}: {messages:?}");
        }

        assert!(messages.iter().all(|message| !message.contains("correct horse")));
    }
}

#[test]
fn a_store_is_not_its_own_target() {
    run(Place::Sqlite, Place::Sqlite, async |pair: Pair| {
        let engine = pair.engine_between(Some(&pair.source), Some(&pair.source));
        let report = preflight(&engine, &StartRequest::default()).await;
        assert_eq!(errors(&report), ["target-distinct"]);
        let is_warned = |check: &Check| check.name == "sync-mode" && check.status == CheckStatus::Warning;
        assert!(report.checks.iter().any(is_warned));
    });
}
