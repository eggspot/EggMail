use std::collections::BTreeMap;
use std::fs;
use std::io::{Seek as _, SeekFrom, Write as _};
use std::path::Path;
use std::time::Duration;

use eggmail_core::{LogLevel, ids};
use eggmail_storage::options::{HistoryMode, QueuePersistence, SqliteSyncMode, StorageOptions};
use eggmail_storage::records::{
    AcceptedMessage, DeliveryAttempt, DeliveryOutcome, InboundActionKind, InboundClaimLimits, InboundMessageDraft,
    MessageEventType, StatCounter, SuppressionReason, SwitchRole, SwitchStage, SwitchState,
};
use eggmail_storage::{Storage, StorageEnvironment, StorageError, StorageErrorKind, instants, metrics};
use eggmail_testkit::{Random, accelerated};
use uuid::Uuid;

use crate::configuration::tenant;
use crate::harness::{
    Claim, DAY, HOUR, MINUTE, START, TENANT_A, TestStore, content, count, draft, only, sorted, together,
};
use crate::inbound::{add_receiving_domain, inbound, stored};
use crate::mail::TestMailbox;

const SWITCH: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_00bb);
const PAGE: usize = 4096;
const TABLE_OF_FILE: [(&str, &str); 5] = [
    ("config.db", "tenant"),
    ("history.db", "message_index"),
    ("mail.db", "mail_message"),
    ("queue.db", "delivery_queue"),
    ("stats.db", "stat_aggregate"),
];

fn database_files(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).expect("the folder is readable");
    let names = entries.map(|entry| entry.expect("the folder is readable").file_name().to_string_lossy().into_owned());
    sorted(names.filter(|name| name.ends_with(".db")))
}

fn overwrite(path: &Path, offset: usize, length: usize) {
    let mut file = fs::OpenOptions::new().write(true).open(path).expect("the file opens");
    file.seek(SeekFrom::Start(offset as u64)).expect("the file is long enough");
    file.write_all(&Random::new(42).bytes(length)).expect("the file is overwritten");
}

fn text(store: &TestStore, file: &str, sql: &str) -> String {
    store.sqlite(file).query_row(sql, [], |row| row.get(0)).unwrap_or_else(|error| panic!("{sql}: {error}"))
}

async fn fill_every_file(store: &TestStore) {
    store.config.upsert_tenant(&tenant(TENANT_A, "Acme")).await.expect("the tenant is saved");
    store.accept_to(&["a@example.org"]).await;
    store.flush().await;
    TestMailbox::create(store).await.add_one("Hello").await;
}

async fn rows_of_every_file(store: &TestStore) -> BTreeMap<&'static str, i64> {
    let mut rows = BTreeMap::new();
    for (file, table) in TABLE_OF_FILE {
        rows.insert(file, store.rows_in(table).await);
    }

    rows
}

async fn in_folder(store: TestStore, name: &str) -> TestStore {
    let directory = store.directory().join(name);
    store.reopen_with(|options| options.sqlite.data_directory = directory).await
}

fn quarantined(store: &TestStore) -> Vec<&str> {
    sorted(store.quarantined_files().iter().map(|quarantined| quarantined.file.as_str()))
}

fn in_memory_queue(options: &mut StorageOptions) {
    options.sqlite.queue_persistence = QueuePersistence::Memory;
}

fn received_by(store: &TestStore, domain: &eggmail_storage::records::Domain, size: usize) -> InboundMessageDraft {
    InboundMessageDraft { raw: store.raw(size), ..inbound(store, domain, InboundActionKind::Forward, store.now()) }
}

async fn fill_until_full<T, F: Future<Output = Result<T, StorageError>>>(add: impl Fn() -> F) -> i64 {
    for added in 0..100 {
        if let Err(error) = add().await {
            assert_eq!(error.kind(), StorageErrorKind::Full, "{error:?}");
            assert!(error.is_unavailable());
            return added;
        }
    }

    panic!("the file never became full");
}

fn values_by_file(series: Vec<eggmail_core::metrics::Series<i64>>) -> BTreeMap<String, i64> {
    series.into_iter().map(|mut series| (series.label_values.remove(0), series.value)).collect()
}

on_sqlite_store! {
    async fn every_part_has_its_own_file(store) {
        let all = ["config.db", "history.db", "mail.db", "queue.db", "stats.db"];
        assert_eq!(database_files(&store.file("")), all);
        let directory = store.directory();
        for (name, mode, persistence, missing) in [
            ("statistics", HistoryMode::StatsOnly, QueuePersistence::Persistent, "history.db"),
            ("memory", HistoryMode::Full, QueuePersistence::Memory, "queue.db"),
        ] {
            let another = store
                .open_another(|options| {
                    options.sqlite.data_directory = directory.join(name);
                    options.history.mode = mode;
                    options.sqlite.queue_persistence = persistence;
                })
                .await;
            another.queue.accept(store.message()).await.expect("the message is accepted");
            let expected: Vec<&str> = all.into_iter().filter(|file| *file != missing).collect();
            assert_eq!(database_files(&directory.join(name)), expected);
            another.close().await;
        }
    }

    async fn a_queue_in_memory_is_lost_at_a_restart_and_health_says_so(store) {
        let store = store.reopen_with(in_memory_queue).await;
        store.accept(store.message()).await;
        assert_eq!(store.claim().await.len(), 1);
        let health = store.health().await;
        assert!(health.warnings.iter().any(|warning| warning == "queue_persistence_memory"), "{health:?}");
        assert_eq!(health.details["sync_mode.queue"], "memory");
        let warnings = store.log.messages(LogLevel::Warning);
        assert!(warnings.iter().any(|warning| warning.contains("QueuePersistence=Memory")), "{warnings:?}");
        let backup = store.back_up(&store.directory().join("backups")).await.expect("the backup is written");
        let files = database_files(&backup.expect("SQLite writes a backup"));
        assert_eq!(files, ["config.db", "history.db", "mail.db", "stats.db"]);

        let store = store.reopen().await;
        assert!(store.claim_at(store.now() + DAY).await.is_empty());
    }

    async fn health_names_the_files_that_run_without_sync(store) {
        use SqliteSyncMode::{Full, Normal, Off};

        let mut store = store;
        for (sync, config_sync, files) in [
            (Off, Full, Some("queue.db,stats.db,history.db")),
            (Off, Off, Some("queue.db,stats.db,config.db,history.db")),
            (Full, Off, Some("config.db")),
            (Normal, Full, None),
            (Full, Normal, None),
        ] {
            store = store
                .reopen_with(|options| {
                    options.sqlite.sync_mode = sync;
                    options.sqlite.config_sync_mode = config_sync;
                })
                .await;
            let health = store.health().await;
            let is_warned = health.warnings.iter().any(|warning| warning == "sqlite_sync_off");
            assert!(health.is_ready);
            assert_eq!(is_warned, files.is_some(), "{sync:?} {config_sync:?}");
            assert_eq!(health.details.get("sqlite_sync_off.files").map(String::as_str), files);
            assert_eq!(health.details["sync_mode.queue"], format!("{sync:?}"));
            assert_eq!(health.details["sync_mode.config"], format!("{config_sync:?}"));
            assert_eq!(health.details["sync_mode.mail"], "Full");
        }
    }

    async fn files_without_sync_are_named_in_the_log_at_start(store) {
        let warnings = store.log.messages(LogLevel::Warning);
        let warning = only(warnings.into_iter().filter(|warning| warning.contains("synchronous=OFF")).collect());
        assert!(warning.contains("queue.db"), "{warning}");
        assert!(!warning.contains("mail.db"), "{warning}");
    }

    async fn ids_are_stored_as_bytes_and_times_as_milliseconds(store) {
        let message = store.accept(store.message()).await;
        let stored = store
            .sqlite("queue.db")
            .query_row("SELECT message_id, typeof(due_at), due_at FROM delivery_queue", [], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
            })
            .expect("the delivery is stored");
        let due_at = instants::to_milliseconds(START);
        assert_eq!(stored, (message.message_id.as_bytes().to_vec(), "integer".to_owned(), due_at));
    }

    async fn only_tables_with_small_rows_are_stored_in_their_key(store) {
        for (file, table, is_in_key) in [
            ("history.db", "message_index", true),
            ("history.db", "message_recipient", true),
            ("history.db", "message_event", true),
            ("history.db", "message_content", false),
            ("history.db", "message_raw_retained", false),
            ("mail.db", "mail_message", false),
            ("queue.db", "message_spool", false),
            ("stats.db", "stat_aggregate", true),
        ] {
            let sql = text(&store, file, &format!("SELECT sql FROM sqlite_master WHERE name = '{table}'"));
            assert_eq!(sql.contains("WITHOUT ROWID"), is_in_key, "{table}");
            assert!(sql.contains("STRICT"), "{table}");
        }
    }

    async fn every_lease_is_free_again_after_a_restart(store) {
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        store.webhooks.enqueue(TENANT_A, &draft("message.delivered"), store.now()).await.expect("the event is queued");
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let received = received_by(&store, &domain, 321);
        store.inbound.accept(vec![received.clone()]).await.expect("the mail is accepted");
        store.accept_to(&["a@example.org", "b@example.org"]).await;
        let claim_inbound = async |store: &TestStore, owner: &str| {
            let limits = InboundClaimLimits::default();
            store.inbound.claim_actions(owner, 5, store.now(), HOUR, &limits).await.expect("actions are claimed")
        };
        assert_eq!(store.claim_with(Claim { lease: HOUR, ..Claim::default() }).await.len(), 2);
        assert_eq!(store.claim_webhooks().await.len(), 1);
        assert_eq!(claim_inbound(&store, "old").await.len(), 1);

        let store = store.reopen().await;
        let claimed = store.claim_as("after-restart").await;
        assert_eq!(claimed.len(), 2);
        assert!(claimed.iter().all(|delivery| delivery.possible_duplicate));
        assert_eq!(store.claim_webhooks().await.len(), 1);
        assert_eq!(only(claim_inbound(&store, "new").await).message.id, received.id);
    }

    async fn a_damaged_file_is_moved_aside_and_the_others_are_kept(store) {
        let mut store = store;
        for (file, _) in TABLE_OF_FILE {
            store = in_folder(store, file).await;
            fill_every_file(&store).await;
            store.close().await;
            overwrite(&store.file(file), 0, 128);
            let damaged = fs::read(store.file(file)).expect("the file is readable");

            store = store.reopen().await;
            assert_eq!(quarantined(&store), [file]);
            let moved = store.quarantined_files()[0].directory.join(file);
            assert!(moved.starts_with(store.file("quarantine")), "{}", moved.display());
            assert_eq!(fs::read(&moved).expect("the damaged file is kept"), damaged);
            let health = store.health().await;
            assert!(health.warnings.contains(&format!("sqlite_quarantined:{file}")), "{health:?}");
            let kept_in = moved.parent().expect("a folder").display().to_string();
            assert!(health.details[&format!("quarantine.{file}")].contains(&kept_in), "{health:?}");
            let errors = store.log.messages(LogLevel::Error);
            assert!(errors.iter().any(|error| error.starts_with(file) && error.contains("integrity check")));
            for (other, rows) in rows_of_every_file(&store).await {
                assert_eq!(rows > 0, other != file, "{other} after {file} was damaged");
            }

            fill_every_file(&store).await;
        }
    }

    async fn overwritten_pages_inside_a_file_are_found(store) {
        let recipients: Vec<String> = (0..400).map(|number| format!("r{number}@example.org")).collect();
        for recipient in &recipients {
            store.accept(AcceptedMessage { raw: store.raw(300), ..store.message_to(&[recipient]) }).await;
        }

        store.close().await;
        let length = fs::metadata(store.file("queue.db")).expect("the file exists").len();
        assert!(length > 8 * PAGE as u64, "the file has only {length} bytes");
        overwrite(&store.file("queue.db"), 3 * PAGE, 3 * PAGE);
        let store = store.reopen().await;
        assert_eq!(quarantined(&store), ["queue.db"]);
        assert!(store.claim_at(store.now() + MINUTE).await.is_empty());
    }

    async fn several_damaged_files_are_moved_aside_together(store) {
        fill_every_file(&store).await;
        store.close().await;
        for file in ["queue.db", "stats.db"] {
            overwrite(&store.file(file), 0, 128);
        }

        let store = store.reopen_with(|options| options.sqlite.quick_check = false).await;
        assert_eq!(quarantined(&store), ["queue.db", "stats.db"]);
        let warnings = store.health().await.warnings;
        assert_eq!(warnings.iter().filter(|warning| warning.starts_with("sqlite_quarantined:")).count(), 2);
    }

    async fn a_healthy_restart_moves_nothing_aside(store) {
        fill_every_file(&store).await;
        let before = rows_of_every_file(&store).await;
        let store = store.reopen().await;
        assert!(store.quarantined_files().is_empty());
        assert!(!store.file("quarantine").exists());
        assert_eq!(rows_of_every_file(&store).await, before);
    }

    async fn gauges_and_commit_measurements_are_kept_per_file(store) {
        let commits = || -> u64 {
            let series = metrics::COMMIT_DURATION.series();
            series.iter().filter(|series| series.label_values == ["queue.db"]).map(|series| series.value.total()).sum()
        };
        let store = store.reopen_with(in_memory_queue).await;
        store.update_gauges();
        for gauge in [&metrics::SYNC_OFF, &metrics::LOG_SIZE, &metrics::QUARANTINED] {
            assert!(!values_by_file(gauge.series()).contains_key("queue.db"));
        }

        assert_eq!(values_by_file(metrics::WRITER_QUEUE_DEPTH.series())["queue.db"], 0);

        let before = commits();
        let store = store
            .reopen_with(|options| {
                options.sqlite.queue_persistence = QueuePersistence::Persistent;
                options.sqlite.config_sync_mode = SqliteSyncMode::Full;
            })
            .await;
        fill_every_file(&store).await;
        store.update_gauges();
        assert!(commits() > before);
        assert!(!metrics::WRITER_BATCH_SIZE.series().is_empty());
        assert!(values_by_file(metrics::LOG_SIZE.series())["queue.db"] > 0);
        let without_sync = values_by_file(metrics::SYNC_OFF.series());
        let without_sync: Vec<(&str, i64)> = without_sync.iter().map(|(file, value)| (file.as_str(), *value)).collect();
        let expected = [("config.db", 0), ("history.db", 1), ("mail.db", 0), ("queue.db", 1), ("stats.db", 1)];
        assert_eq!(without_sync, expected);
        assert!(values_by_file(metrics::QUARANTINED.series()).values().all(|value| *value == 0));

        store.close().await;
        overwrite(&store.file("stats.db"), 0, 128);
        let store = store.reopen().await;
        store.update_gauges();
        let moved_aside = values_by_file(metrics::QUARANTINED.series());
        assert_eq!((moved_aside["stats.db"], moved_aside["queue.db"]), (1, 0));
    }

    async fn a_full_disk_is_reported_and_keeps_what_was_stored(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        store.accept(store.message()).await;
        let first = received_by(&store, &domain, 1024);
        store.inbound.accept(vec![first.clone()]).await.expect("the mail is accepted");
        store.close().await;
        let pages = u32::try_from(store.stored_number("queue.db", "PRAGMA page_count")).expect("a small file");
        let store = store.reopen_with(|options| options.sqlite.max_page_count = Some(pages + 8)).await;
        let large = 64 * 1024;
        let sent = fill_until_full(|| {
            store.queue.accept(AcceptedMessage { raw: store.raw(large), ..store.message() })
        })
        .await;
        let received = fill_until_full(|| store.inbound.accept(vec![received_by(&store, &domain, large)])).await;
        assert_eq!(store.queue_statistics().await.queued, 1 + sent);
        assert_eq!(store.rows_in("inbound_message").await, 1 + received);
        assert!(stored(&store, first.id).await.is_some());

        let store = store.reopen_with(|options| options.sqlite.max_page_count = None).await;
        store.accept(AcceptedMessage { raw: store.raw(large), ..store.message() }).await;
        assert_eq!(store.queue_statistics().await.queued, 2 + sent);
    }

    async fn a_fenced_source_is_left_untouched_by_a_restart(store) {
        store.accept_to(&["a@example.org"]).await;
        store.claim_with(Claim { lease: HOUR, ..Claim::default() }).await;
        let fenced = SwitchState {
            switch_id: SWITCH,
            role: SwitchRole::Source,
            stage: SwitchStage::Fenced,
            updated_at: store.now(),
            detail: None,
        };
        store.transfer.set_state(&fenced).await.expect("the state is saved");
        let store = store.reopen().await;
        assert!(store.transfer.gate().is_closed());
        let refused = store.queue.accept(store.message()).await.expect_err("the store is fenced");
        assert_eq!(refused.kind(), StorageErrorKind::Fenced);
        assert!(store.claim_at(store.now() + DAY).await.is_empty());
        let leased = "SELECT count(*) FROM delivery_queue WHERE lease_owner IS NOT NULL";
        assert_eq!(store.stored_number("queue.db", leased), 1);
    }

    async fn a_message_without_a_history_entry_is_delivered_like_any_other(store) {
        let kept = store.accept_to(&["a@example.org"]).await;
        let gap = store.accept_to(&["b@example.org", "c@example.org"]).await;
        store.flush().await;
        let history = store.sqlite("history.db");
        for table in ["message_index", "message_recipient", "message_content", "message_event"] {
            let sql = format!("DELETE FROM {table} WHERE message_id = ?1");
            history.execute(&sql, [gap.message_id.as_bytes().as_slice()]).expect("the rows are deleted");
        }

        drop(history);
        let store = store.reopen().await;
        assert_eq!(store.detail(gap.message_id).await, None);
        assert!(store.raw_of(gap.message_id).await.is_some());
        let claimed = store.claim().await;
        assert_eq!(claimed.len(), 3);
        for delivery in &claimed {
            let bounces = delivery.recipient.as_str() == "c@example.org";
            let outcome = if bounces { DeliveryOutcome::Failed } else { DeliveryOutcome::Delivered };
            let suppress = bounces.then_some(SuppressionReason::HardBounce);
            store.record_attempt(DeliveryAttempt { suppress, ..store.attempt(delivery, outcome) }).await;
        }

        let queue = store.queue_statistics().await;
        assert_eq!((queue.queued, queue.leased, queue.deferred, queue.spool_bytes), (0, 0, 0, 0));
        assert!(store.config.is_suppressed(TENANT_A, "c@example.org").await.expect("readable"));
        assert_eq!(store.detail(gap.message_id).await, None);
        assert!(store.event_types(kept.message_id).await.contains(&MessageEventType::Delivered));
        let rows = store.hourly(Some(TENANT_A)).await;
        assert_eq!((count(&rows, StatCounter::Delivered), count(&rows, StatCounter::HardBounce)), (2, 1));
    }

    async fn slow_commits_are_advised(store) {
        assert_eq!(store.postgres_pressure(), None);
        for (limit, is_advisory) in [(Duration::from_nanos(1), true), (HOUR, false)] {
            let mut options = store.options.clone();
            options.sqlite.data_directory = store.directory().join(format!("advised-{is_advisory}"));
            options.sqlite.pressure_commit_p99 = limit;
            let timed = Storage::open(options, StorageEnvironment::default()).await.expect("the store opens");
            for _ in 0..25 {
                timed.queue.accept(store.message()).await.expect("the message is accepted");
            }

            let pressure = timed.sqlite_pressure().expect("SQLite measures its pressure");
            assert!(pressure.commit_samples >= 20, "{pressure:?}");
            assert_eq!(pressure.is_advisory, is_advisory, "{pressure:?}");
            timed.close().await;
        }
    }

    async fn many_readers_work_while_mail_is_accepted(store) {
        let messages = together((0..20).map(|_| store.accept(store.message()))).await;
        let read = together(messages.iter().cycle().take(200).map(|message| store.raw_of(message.message_id)));
        let accepted = together((0..50).map(|_| store.accept(store.message())));
        let (read, _) = tokio::join!(read, accepted);
        for (raw, message) in read.into_iter().zip(messages.iter().cycle()) {
            assert_eq!(raw.as_ref(), Some(&message.raw));
        }

        assert_eq!(store.queue_statistics().await.queued, 70);
    }

    async fn a_queue_in_memory_loses_only_its_mail_at_every_kill(store) {
        let seed = accelerated::seed(4242);
        let mut random = Random::new(seed);
        let mut store = store.reopen_with(in_memory_queue).await;
        let mut handed_out = Vec::new();
        let mut tenants = Vec::new();
        let mut saved = 0;
        for cycle in 0..accelerated::scaled(25) {
            let at = format!("seed {seed}, cycle {cycle}");
            let mut accepted = 0;
            let mut waiting = Vec::new();
            for _ in 0..random.in_range(1..5) {
                let addresses: Vec<String> =
                    (0..random.in_range(1..4)).map(|number| format!("user{number}@dest.example")).collect();
                let recipients: Vec<&str> = addresses.iter().map(String::as_str).collect();
                waiting.push(store.accept_to(&recipients).await.message_id);
                accepted += recipients.len() as i64;
            }

            let claimed = store.claim().await;
            assert_eq!(claimed.len() as i64, accepted, "{at}");
            for delivery in &claimed {
                assert!(!handed_out.contains(&delivery.delivery_id), "{at}: a lost delivery came back");
                handed_out.push(delivery.delivery_id);
            }

            for delivery in &claimed[..random.below(claimed.len())] {
                store.record(delivery, DeliveryOutcome::Delivered).await;
            }

            let added = tenant(ids::new_id(), &format!("T{cycle}"));
            store.config.upsert_tenant(&added).await.expect("the tenant is saved");
            tenants.push(added.id);
            if random.chance(2) {
                store.flush().await;
                saved += accepted;
            }

            store.clock.advance(MINUTE * random.in_range(1..600) as u32);
            store = store.kill().await;
            let queue = store.queue_statistics().await;
            assert_eq!((queue.queued, queue.leased, queue.deferred, queue.spool_bytes), (0, 0, 0, 0), "{at}");
            for message_id in waiting {
                assert_eq!(store.raw_of(message_id).await, None, "{at}");
            }

            let stored = store.config.tenants().await.expect("the tenants are readable");
            assert_eq!(sorted(stored.iter().map(|tenant| tenant.id)), sorted(tenants.iter().copied()), "{at}");
            assert_eq!(count(&store.hourly(None).await, StatCounter::Accepted), saved, "{at}");
            assert!(store.quarantined_files().is_empty(), "{at}");
        }
    }

    async fn content_is_kept_through_a_restart(store) {
        let subject = "Grüße 😀";
        let message = store.accept(AcceptedMessage { content: Some(content(subject)), ..store.message() }).await;
        let store = store.reopen().await;
        let detail = store.detail(message.message_id).await.expect("the entry is kept");
        assert_eq!(detail.summary.subject.as_deref(), Some(subject));
    }
}

on_persistent_stores! {
    async fn data_of_every_part_survives_a_restart(store) {
        store.config.upsert_tenant(&tenant(TENANT_A, "Acme")).await.expect("the tenant is saved");
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let received = received_by(&store, &domain, 321);
        store.inbound.accept(vec![received.clone()]).await.expect("the mail is accepted");
        let message = store.accept(AcceptedMessage { retain_raw: true, ..store.message() }).await;
        let mailbox = TestMailbox::create(&store).await;
        let (mailbox_id, kept) = (mailbox.id, mailbox.add_one("Kept").await);
        let store = store.reopen().await;
        assert_eq!(store.claim_as("after-restart").await.len(), 1);
        assert_eq!(store.raw_of(message.message_id).await, Some(message.raw));
        assert!(store.detail(message.message_id).await.is_some());
        assert_eq!(only(store.config.tenants().await.expect("readable")).name, "Acme");
        assert_eq!(count(&store.hourly(Some(TENANT_A)).await, StatCounter::Accepted), 1);
        assert_eq!(stored(&store, received.id).await.map(|received| received.size), Some(321));
        let mailbox = TestMailbox { store: &store, id: mailbox_id };
        assert_eq!(mailbox.existing(kept.id).await, Some(kept));
    }

    async fn a_held_queue_is_still_held_after_a_restart(store) {
        store.accept_to(&["a@example.org", "b@example.org"]).await;
        store.transfer.hold_queue(SWITCH).await.expect("the queue is held");
        let store = store.reopen().await;
        assert!(!store.transfer.gate().is_closed());
        assert!(store.claim().await.is_empty());
        store.transfer.release_queue(SWITCH).await.expect("the queue is released");
        assert_eq!(store.claim().await.len(), 2);
    }

    async fn statistics_are_saved_by_a_timer_and_by_a_clean_close(store) {
        let store = store
            .reopen_with(|options| {
                options.sqlite.stats_flush_interval = Duration::from_millis(100);
                options.postgres.stats_flush_interval = Duration::from_millis(100);
            })
            .await;
        store.accept_to(&["a@one.example", "b@one.example"]).await;
        while store.rows_in("stat_aggregate").await == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let store = store
            .reopen_with(|options| {
                options.sqlite.stats_flush_interval = Duration::ZERO;
                options.postgres.stats_flush_interval = Duration::ZERO;
            })
            .await;
        store.accept_to(&["c@one.example"]).await;
        let store = store.reopen().await;
        let until = store.now() + DAY;
        let period = eggmail_storage::records::StatPeriod::Hour;
        let rows = store.statistics.query(None, START - DAY, until, period).await.expect("readable");
        assert_eq!(count(&rows, StatCounter::Accepted), 3);
    }
}
