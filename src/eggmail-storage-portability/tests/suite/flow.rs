use std::time::Duration;

use bytes::Bytes;
use eggmail_storage::StorageErrorKind;
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{
    CounterScope, InboundClaimLimits, InboundMessageQuery, IntakeResult, MailQuery, StoredBody, SwitchStage,
};
use eggmail_storage_portability::{
    Activation, CheckStatus, ErrorKind, ImportScope, StartRequest, SwitchMode, SwitchStatus,
};
use uuid::Uuid;

use crate::rig::{DAY, MINUTE, Pair, START, Store, assert_fails, assert_same_content, unobserved};
use crate::seed::{LARGE_BODY, QUEUED_DELIVERIES, TENANT, accept, fill, idempotent, message};

async fn raw_of(store: &Store, message_id: Uuid) -> Bytes {
    store.storage.queue.raw(message_id).await.expect("the spool is readable").expect("the message is queued")
}

async fn received_mail(store: &Store) -> usize {
    let query = InboundMessageQuery::of_tenant(TENANT);
    store.storage.inbound.search(&query).await.expect("the received mail is readable").items.len()
}

async fn claim_inbound(store: &Store) -> usize {
    let limits = InboundClaimLimits::default();
    let claimed = store.storage.inbound.claim_actions("worker", 10, START + DAY, MINUTE, &limits).await;
    claimed.expect("the actions are readable").len()
}

async fn claim_webhooks(store: &Store) -> usize {
    let claimed = store.storage.webhooks.claim("dispatcher", 100, START + DAY, MINUTE).await;
    claimed.expect("the outbox is readable").len()
}

async fn assert_refuses_mail(store: &Store) {
    let refused = store.storage.queue.accept(message(START, &["late@example.org"], Bytes::from_static(b"x"))).await;
    assert_eq!(refused.expect_err("the store is closed").kind(), StorageErrorKind::Fenced);
}

async fn assert_runtime_state_moved(pair: &Pair, domain_id: Uuid) {
    for store in [&pair.source, &pair.target] {
        let config = &store.storage.config;
        let checks = config.domain_record_checks(domain_id).await.expect("the checks are readable");
        let mut statuses: Vec<&str> = checks.iter().map(|check| check.status.as_str()).collect();
        statuses.sort_unstable();
        assert_eq!(statuses, ["invalid", "missing", "ok"]);
        let buckets = config
            .tls_report_buckets(START.unix_timestamp() / 86_400 + 1, 100)
            .await
            .expect("the buckets are readable");
        let buckets: Vec<_> = buckets.iter().map(|bucket| (bucket.policy_domain.as_str(), bucket.attempts)).collect();
        assert_eq!(buckets, [("partner.example", 2)]);
        let counters = config.sending_counters(0, 0).await.expect("the counters are readable");
        let counters: Vec<_> = counters.iter().map(|counter| (counter.scope, counter.count)).collect();
        assert_eq!(counters, [(CounterScope::Tenant, 17)]);
    }
}

between_stores! {
    async fn draining_moves_everything_and_leaves_the_old_data_alone(pair) {
        let seeded = fill(&pair.source).await;
        let engine = pair.engine();
        let request = pair.request(SwitchMode::Drain);
        let report = engine.preflight(&request).await.expect("the preflight runs");
        assert!(report.can_proceed(), "{report:?}");
        assert_eq!(report.source_rows["delivery_queue"], QUEUED_DELIVERIES as u64);

        let started = engine.start(&request, &unobserved).await.expect("the switch starts");
        assert_eq!((started.source, started.mode), (Some(SwitchStage::Draining), Some(SwitchMode::Drain)));
        assert!(!pair.host.accepts() && pair.host.dispatches());
        let early = engine.export(&pair.bundle(), false, &unobserved).await;
        assert_fails(early, ErrorKind::Refused, "not drained yet (6 deliveries remain)");
        let still_draining = engine.advance().await.expect("the switch is looked at");
        assert_eq!(still_draining.source, Some(SwitchStage::Draining));

        pair.source.deliver_everything().await;
        let exported = pair.export(&engine).await;
        assert!(exported.is_history_complete);
        assert_eq!(pair.source.stage().await, Some(SwitchStage::Fenced));
        assert!(!pair.host.dispatches());
        let imported = pair.import(&engine, ImportScope::All).await;
        assert_eq!((imported.rows, imported.chunks_already_applied), (exported.rows, 0));
        assert_eq!(pair.target.stage().await, Some(SwitchStage::Importing));
        let verified = pair.verified(&engine).await;
        assert_eq!(pair.target.stage().await, Some(SwitchStage::Verified));
        assert!(verified.tables.iter().all(|table| table.is_checksum_equal));
        let with_secrets: Vec<_> = verified.tables.iter().filter_map(|table| table.are_secrets_equal).collect();
        assert_eq!(with_secrets, [true; 7]);

        engine.confirm().await.expect("the target is confirmed");
        let activation = engine.activate().await.expect("the target is activated");
        let names = [&pair.source, &pair.target].map(|store| store.storage.options().backend.name());
        assert_eq!(activation.patch(), Some(format!("{} to {}", names[0], names[1]).as_str()));
        assert!(matches!(activation, Activation::CutoverPatch { .. }));
        assert!(engine.status().await.expect("the status is readable").is_activated);
        pair.target.activate().await;

        pair.assert_same_content(true).await;
        assert_runtime_state_moved(&pair, seeded.domain.id).await;
        assert_eq!(pair.target.count("delivery_queue").await, 0);
        let again = accept(&pair.target, idempotent("again@example.org")).await;
        assert!(matches!(again, IntakeResult::DuplicateIdempotencyKey { .. }), "{again:?}");
        assert_refuses_mail(&pair.source).await;

        let finalized = engine.finalize(false, None).await.expect("the switch is finalized");
        assert_eq!(finalized.source, Some(SwitchStage::Finalized));
        assert!(pair.bundle().directory.exists());
        let calls: Vec<_> = pair.activator.calls().into_iter().map(|(call, _)| call).collect();
        assert_eq!(calls, ["activate", "forget"]);
    }

    async fn quiescing_moves_queued_mail_once_with_its_retry_state(pair) {
        let seeded = fill(&pair.source).await;
        let before = pair.source.content_of("delivery_queue").await;
        assert_eq!(before.len(), QUEUED_DELIVERIES);
        assert!(before.iter().any(|row| row.contains("try again later")));
        let exported = pair.confirmed(&pair.engine()).await;
        assert_eq!(pair.host.waited(), Some(Duration::from_secs(30)));
        let events = pair.source.count("webhook_outbox").await;
        assert_eq!(exported.held_rows, (QUEUED_DELIVERIES + events + 1) as u64, "one inbound action waits");

        assert_eq!(pair.target.content_of("delivery_queue").await, before);
        assert_refuses_mail(&pair.target).await;
        for store in [&pair.source, &pair.target] {
            assert!(store.claim().await.is_empty());
            assert_eq!((claim_webhooks(store).await, claim_inbound(store).await), (0, 0));
        }

        pair.target.activate().await;
        assert_eq!(pair.target.claim().await.len(), QUEUED_DELIVERIES);
        assert_eq!((claim_webhooks(&pair.target).await, claim_inbound(&pair.target).await), (events, 1));
        assert!(pair.source.claim().await.is_empty());
        assert_eq!((claim_webhooks(&pair.source).await, claim_inbound(&pair.source).await), (0, 0));
        assert_eq!((received_mail(&pair.source).await, received_mail(&pair.target).await), (3, 3));
        for message_id in &seeded.queued {
            assert_eq!(raw_of(&pair.source, *message_id).await, raw_of(&pair.target, *message_id).await);
        }

        assert_eq!(raw_of(&pair.target, seeded.queued[1]).await.len(), LARGE_BODY);
        let again = accept(&pair.target, idempotent("again@example.org")).await;
        assert!(matches!(again, IntakeResult::DuplicateIdempotencyKey { .. }), "{again:?}");
    }

    async fn a_mailbox_is_searchable_after_the_move(pair) {
        fill(&pair.source).await;
        pair.confirmed(&pair.engine()).await;
        pair.target.activate().await;
        let mailbox = pair.target.storage.config.mailbox_by_address("hello@example.com").await;
        let mailbox = mailbox.expect("the address is looked up").expect("the mailbox moved");
        let query = MailQuery { text: Some("bao cao".to_owned()), ..MailQuery::default() };
        let found = pair.target.storage.mail.search(mailbox.id, &query).await.expect("the search is answered").items;
        assert_eq!(found.len(), 1);
        let body = pair.target.storage.mail.body(mailbox.id, found[0].id).await.expect("the body is readable");
        let body = body.expect("the body moved").content;
        assert!(matches!(body, StoredBody::Inline(raw) if raw.len() == 2000));
    }

    async fn a_target_without_history_gets_everything_else_and_says_so(pair) {
        let pair = pair.reopen_target_with(|options| options.history.mode = HistoryMode::StatsOnly).await;
        fill(&pair.source).await;
        let engine = pair.engine();
        let report = engine.preflight(&pair.request(SwitchMode::Quiesce)).await.expect("the preflight runs");
        assert!(report.can_proceed(), "{report:?}");
        assert!(report.not_carried.iter().any(|text| text.contains("StatsOnly")));
        let history = report.checks.iter().find(|check| check.name == "history").expect("history is checked");
        assert_eq!(history.status, CheckStatus::Warning);
        pair.quiesce(&engine).await;
        pair.export(&engine).await;
        let imported = pair.import(&engine, ImportScope::All).await;
        assert!(imported.notes.iter().any(|note| note.contains("StatsOnly")), "{:?}", imported.notes);
        assert_eq!(imported.history_chunks, 0);
        pair.verified(&engine).await;
        pair.assert_same_content(false).await;
        assert!(pair.source.count("message_index").await > 0);
    }

    async fn a_source_without_history_has_none_to_move(pair) {
        let pair = pair.reopen_source_with(|options| options.history.mode = HistoryMode::StatsOnly).await;
        fill(&pair.source).await;
        assert!(pair.confirmed(&pair.engine()).await.is_history_complete);
        pair.assert_same_content(false).await;
        assert_eq!(pair.target.count("message_index").await, 0);
    }

    async fn the_way_back_is_the_same_switch_in_reverse(pair) {
        fill(&pair.source).await;
        let forward = pair.engine();
        pair.confirmed(&forward).await;
        pair.target.activate().await;
        forward.finalize(true, None).await.expect("the switch is finalized");
        assert!(!pair.bundle().directory.exists());
        accept(&pair.target, message(START, &["new@example.org"], Bytes::from_static(b"Subject: new\r\n\r\n"))).await;

        let third = pair.another_store("third").await;
        let back = pair.engine_between(Some(&pair.target), Some(&third));
        pair.confirmed(&back).await;
        third.activate().await;
        assert_same_content(&pair.target, &third, true).await;
        assert_eq!(third.claim().await.len(), QUEUED_DELIVERIES + 1);
        assert_eq!(pair.target.stage().await, Some(SwitchStage::Fenced));
        assert_eq!(pair.source.stage().await, Some(SwitchStage::Finalized));
        third.storage.close().await;
    }

    async fn the_status_says_what_comes_next(pair) {
        fill(&pair.source).await;
        let engine = pair.engine();
        let summary = async || {
            let SwitchStatus { summary, .. } = engine.status().await.expect("the status is readable");
            summary
        };
        assert_eq!(summary().await, "No switch in progress.");
        engine.start(&pair.request(SwitchMode::Drain), &unobserved).await.expect("the switch starts");
        assert!(summary().await.starts_with("Source draining"));
        engine.roll_back(false).await.expect("the switch is rolled back");
        assert_eq!(summary().await, "No switch in progress.");
        pair.quiesce(&engine).await;
        assert_eq!(summary().await, "Source fenced; export the bundle next.");
        pair.export(&engine).await;
        pair.import(&engine, ImportScope::All).await;
        assert_eq!(summary().await, "Target importing.");
        pair.verified(&engine).await;
        assert_eq!(summary().await, "Target verified; confirm next.");
        engine.confirm().await.expect("the target is confirmed");
        assert_eq!(summary().await, "Target confirmed; activate next.");
        engine.activate().await.expect("the target is activated");
        assert_eq!(summary().await, "Activated: restart the application on the new backend.");
        pair.target.activate().await;
        assert_eq!(summary().await, "Target active; finalize when satisfied.");
        engine.finalize(false, None).await.expect("the switch is finalized");
        assert_eq!(summary().await, "Finalized: the source is retired.");
    }

    async fn a_failed_quiesce_leaves_a_switch_that_can_be_rolled_back(pair) {
        fill(&pair.source).await;
        pair.host.fail_from_now_on();
        let engine = pair.engine();
        let failed = engine.start(&pair.request(SwitchMode::Quiesce), &unobserved).await;
        assert_fails(failed, ErrorKind::Failed, "the disk is full");
        assert_eq!(pair.source.stage().await, Some(SwitchStage::Quiescing));
        engine.roll_back(false).await.expect("the switch is rolled back");
        assert!(pair.host.accepts() && pair.host.dispatches());
        assert_eq!(pair.source.claim().await.len(), QUEUED_DELIVERIES);
    }

    async fn several_processes_can_share_the_work(pair) {
        fill(&pair.source).await;
        let (source, target) = (Some(&pair.source), Some(&pair.target));
        pair.quiesce(&pair.engine()).await;
        pair.export(&pair.engine_between(source, None)).await;
        pair.import(&pair.engine_between(None, target), ImportScope::All).await;
        pair.verified(&pair.engine_between(None, target)).await;
        pair.engine_between(None, target).confirm().await.expect("the target is confirmed");
        let status = pair.engine().status().await.expect("the status is readable");
        assert_eq!((status.source, status.target), (Some(SwitchStage::Fenced), Some(SwitchStage::Confirmed)));
        assert_eq!((status.mode, status.bundle), (Some(SwitchMode::Quiesce), Some(pair.bundle().directory)));
        let offline = pair.engine_between(None, target).start(&StartRequest::default(), &unobserved).await;
        assert_fails(offline, ErrorKind::Refused, "source store is not configured");
    }
}
