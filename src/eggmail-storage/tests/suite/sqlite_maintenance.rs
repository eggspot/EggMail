use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eggmail_storage::instants;
use eggmail_storage::records::{
    AcceptedMessage, DeliveryAttempt, DeliveryOutcome, InboundActionKind, InboundMessageQuery, MaintenanceReport,
    MessageContent,
};
use eggmail_testkit::accelerated;

use crate::configuration::tenant;
use crate::harness::{Claim, DAY, HOUR, START, TENANT_A, TestStore, content, draft, key, only, sorted, together};
use crate::inbound::{add_receiving_domain, inbound};
use crate::mail::TestMailbox;

const ROWS_OF_HISTORY: &str = "SELECT (SELECT count(*) FROM message_index) + (SELECT count(*) FROM message_event) \
    + (SELECT count(*) FROM message_recipient) + (SELECT count(*) FROM message_content) \
    + (SELECT count(*) FROM message_raw_retained)";

fn size_of(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}

fn footprint(store: &TestStore, file: &str) -> u64 {
    size_of(&store.file(file)) + size_of(&store.file(&format!("{file}-wal")))
}

fn rows_of(reports: &[MaintenanceReport], job: &str) -> u64 {
    only(reports.iter().filter(|report| report.job == job).collect()).rows
}

async fn commands_of(store: &TestStore, part: &str) -> u64 {
    store.health().await.details[&format!("writer.{part}.commands")].parse().expect("a number")
}

async fn short_retention(store: TestStore, metadata_days: u32, batch: usize) -> TestStore {
    store
        .reopen_with(|options| {
            options.retention.metadata_days = metadata_days;
            options.retention.webhook_outbox_days = 3;
            options.retention.webhook_attempt_log_days = 3;
            options.content.retention_days = 6;
            options.content.max_stored_body_bytes = 1 << 20;
            options.sqlite.retention_delete_batch_size = batch;
            options.sqlite.retention_delete_pause = Duration::from_millis(1);
        })
        .await
}

async fn leave_raw_waiting_for_history(store: &TestStore) -> AcceptedMessage {
    let message = store.accept(AcceptedMessage { retain_raw: true, ..store.message() }).await;
    store.claim_one().await;
    store
        .sqlite("queue.db")
        .execute_batch(
            "DELETE FROM delivery_queue; UPDATE message_spool SET pending_recipients = 0, awaiting_retention = 1",
        )
        .expect("the state of a killed process is written");
    message
}

on_sqlite_store! {
    async fn expired_history_is_deleted_in_batches_and_its_space_is_returned(store) {
        let store = short_retention(store, 20, 25).await;
        let large = MessageContent {
            text: Some("x".repeat(20_000)),
            html: Some(format!("<p>{}</p>", "y".repeat(20_000))),
            ..content("Large")
        };
        for _ in 0..150 {
            store.accept(AcceptedMessage { content: Some(large.clone()), ..store.message() }).await;
        }

        store.maintain().await;
        let history = store.file("history.db");
        let before = size_of(&history);
        assert!(before > 4_000_000, "history.db has only {before} bytes");
        let commands = commands_of(&store, "history").await;

        store.clock.advance(40 * DAY);
        let reports = store.maintain().await;
        assert!(rows_of(&reports, "retention.metadata") >= 450, "{reports:?}");
        assert!(rows_of(&reports, "retention.content") >= 150, "{reports:?}");
        assert!(rows_of(&reports, "vacuum.incremental") > 0, "{reports:?}");
        assert!(commands_of(&store, "history").await - commands >= 6, "the rows go in several transactions");
        assert_eq!(store.stored_number("history.db", ROWS_OF_HISTORY), 0);
        assert_eq!(store.stored_number("history.db", "PRAGMA freelist_count"), 0);
        let after = size_of(&history);
        assert!(after < before / 4, "history.db went from {before} to {after} bytes");
    }

    async fn the_log_of_an_idle_file_is_emptied(store) {
        for _ in 0..50 {
            store.accept(AcceptedMessage { raw: store.raw(8192), ..store.message() }).await;
        }

        let log = store.file("queue.db-wal");
        assert!(size_of(&log) > 0);
        store.maintain().await;
        assert_eq!(size_of(&log), 0);
        assert_eq!(store.queue_statistics().await.queued, 50);
    }

    async fn expired_idempotency_keys_are_deleted(store) {
        for (name, wait) in [("a", Duration::ZERO), ("b", 23 * HOUR), ("c", 2 * HOUR)] {
            store.accept(AcceptedMessage { idempotency: key(name), ..store.message() }).await;
            store.clock.advance(wait);
        }

        let reports = store.maintain().await;
        assert_eq!(rows_of(&reports, "idempotency.expired"), 2);
        assert_eq!(store.stored_number("queue.db", "SELECT count(*) FROM api_idempotency_key"), 1);
    }

    async fn an_interrupted_move_of_a_raw_message_is_finished_at_the_next_start(store) {
        let message = leave_raw_waiting_for_history(&store).await;
        assert!(store.raw_of(message.message_id).await.is_some());
        assert_eq!(store.retained(TENANT_A, message.message_id).await, None);
        let store = store.reopen().await;
        assert_eq!(store.retained(TENANT_A, message.message_id).await, Some(message.raw));
        assert_eq!(store.raw_of(message.message_id).await, None);
    }

    async fn a_raw_message_already_in_history_is_only_removed_from_the_spool(store) {
        let message = leave_raw_waiting_for_history(&store).await;
        let sql = "INSERT INTO message_raw_retained (day, message_id, tenant_id, raw, retained_at, stored_bytes) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
        let retained = (
            instants::day_of(message.message_id),
            message.message_id.as_bytes().as_slice(),
            TENANT_A.as_bytes().as_slice(),
            &message.raw[..],
            instants::to_milliseconds(START),
            message.raw.len() as i64,
        );
        store.sqlite("history.db").execute(sql, retained).expect("the raw message is written");
        let reports = store.maintain().await;
        assert_eq!(rows_of(&reports, "queue.reconcile"), 1);
        assert_eq!(store.raw_of(message.message_id).await, None);
        assert_eq!(store.stored_number("history.db", "SELECT count(*) FROM message_raw_retained"), 1);
    }

    async fn a_backup_restores_every_file(store) {
        store.config.upsert_tenant(&tenant(TENANT_A, "Acme")).await.expect("the tenant is saved");
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        let message = store.accept_to(&["a@example.org", "b@example.org"]).await;
        store.flush().await;
        TestMailbox::create(&store).await.add_one("Hello").await;
        let backup = store.back_up(&store.directory().join("backups")).await.expect("the backup is written");
        let backup = backup.expect("SQLite writes a backup");
        let files = fs::read_dir(&backup).expect("the backup is readable");
        let files = sorted(files.map(|file| file.expect("readable").file_name().into_string().expect("a plain name")));
        assert_eq!(files, ["config.db", "history.db", "mail.db", "queue.db", "stats.db"]);

        let store = store.reopen_with(|options| options.sqlite.data_directory = backup).await;
        assert!(store.quarantined_files().is_empty());
        assert_eq!(store.claim().await.len(), 2);
        assert_eq!(store.raw_of(message.message_id).await, Some(message.raw));
        assert!(store.detail(message.message_id).await.is_some());
        for (table, rows) in [("tenant", 1), ("webhook_endpoint", 1), ("mail_message", 1), ("stat_aggregate", 1)] {
            assert_eq!(store.rows_in(table).await, rows, "{table}");
        }
    }

    async fn a_backup_taken_while_mail_arrives_is_consistent(store) {
        together((0..30).map(|_| store.accept(store.message()))).await;
        let directory = store.directory().join("backups");
        let arriving = async {
            loop {
                store.accept(store.message()).await;
            }
        };
        let backup = tokio::select! {
            backup = store.back_up(&directory) => backup.expect("the backup is written"),
            () = arriving => unreachable!("mail arrives until the backup is written"),
        };
        let backup = backup.expect("SQLite writes a backup");
        for file in fs::read_dir(&backup).expect("the backup is readable") {
            let path = file.expect("the backup is readable").path();
            let copy = rusqlite::Connection::open(&path).expect("the copy opens");
            let answer: String =
                copy.query_row("PRAGMA integrity_check", [], |row| row.get(0)).expect("the copy is checked");
            assert_eq!(answer, "ok", "{}", path.display());
        }

        let queue = rusqlite::Connection::open(backup.join("queue.db")).expect("the copy opens");
        let read = |sql: &str| queue.query_row(sql, [], |row| row.get::<_, i64>(0)).expect("the copy is readable");
        assert!(read("SELECT count(*) FROM delivery_queue") >= 30);
        assert_eq!(read("SELECT count(*) FROM delivery_queue"), read("SELECT count(*) FROM message_spool"));
    }

    async fn files_stop_growing_with_steady_traffic_and_shrink_without_it(store) {
        let store = short_retention(store, 12, 11).await;
        let days = accelerated::scaled(32);
        let (mut history, mut queue) = (Vec::new(), Vec::new());
        for day in 0..days {
            store.clock.set_wall_clock(START + DAY * day as u32);
            for _ in 0..15 {
                store.accept(AcceptedMessage { raw: store.raw(20_000), retain_raw: true, ..store.message() }).await;
            }

            for delivery in store.claim().await {
                store.record(&delivery, DeliveryOutcome::Delivered).await;
            }

            store.maintain().await;
            history.push(footprint(&store, "history.db"));
            queue.push(footprint(&store, "queue.db"));
        }

        let steady_from = 16;
        let middle = steady_from + (days - steady_from) / 2;
        let highest = |sizes: &[u64]| sizes.iter().copied().max().unwrap_or(0);
        for (file, sizes) in [("history.db", &history), ("queue.db", &queue)] {
            let (early, late) = (highest(&sizes[steady_from..middle]), highest(&sizes[middle..]));
            assert!(late <= early + early / 5 + 131_072, "{file} kept growing from {early} to {late} bytes");
        }

        store.clock.set_wall_clock(START + DAY * (days + 20) as u32);
        store.maintain().await;
        store.maintain().await;
        let (peak, after) = (highest(&history), footprint(&store, "history.db"));
        assert!(after < peak / 3, "history.db went from {peak} to {after} bytes");
        assert_eq!(store.stored_number("history.db", ROWS_OF_HISTORY), 0);
    }

    async fn mail_flows_between_the_batches_of_a_large_cleanup(store) {
        let store = short_retention(store, 12, 5).await;
        for _ in 0..80 {
            store.accept(store.message()).await;
        }

        for delivery in store.claim().await {
            let webhook_events = vec![draft("message.delivered")];
            let attempt = store.attempt(&delivery, DeliveryOutcome::Delivered);
            store.record_attempt(DeliveryAttempt { webhook_events, ..attempt }).await;
        }

        store.clock.advance(40 * DAY);
        let is_cleaned = AtomicBool::new(false);
        let cleanup = async {
            let reports = store.maintain().await;
            is_cleaned.store(true, Ordering::Relaxed);
            reports
        };
        let traffic = async {
            let (mut accepted, mut delivered) = (0, 0);
            while delivered < 20 || (delivered < 200 && !is_cleaned.load(Ordering::Relaxed)) {
                store.accept(store.message()).await;
                accepted += 1;
                for delivery in store.claim_with(Claim { max: 10, ..Claim::default() }).await {
                    store.record(&delivery, DeliveryOutcome::Delivered).await;
                    delivered += 1;
                }
            }

            accepted
        };
        let (reports, accepted) = tokio::join!(cleanup, traffic);
        assert!(rows_of(&reports, "retention.metadata") >= 160, "{reports:?}");
        assert_eq!(store.rows_in("message_index").await, accepted);
        let queue = store.queue_statistics().await;
        assert_eq!((queue.queued, queue.leased, queue.deferred), (0, 0, 0));
    }

    async fn expired_inbound_mail_is_deleted_in_batches(store) {
        let store = store.reopen_with(|options| options.sqlite.retention_delete_batch_size = 10).await;
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let received_at = START - 9 * DAY;
        let old = (0..25).map(|_| inbound(&store, &domain, InboundActionKind::Store, received_at));
        store.inbound.accept(old.collect()).await.expect("the mail is accepted");
        let fresh = inbound(&store, &domain, InboundActionKind::Store, START);
        store.inbound.accept(vec![fresh.clone()]).await.expect("the mail is accepted");
        assert_eq!(rows_of(&store.maintain().await, "inbound_retention"), 25);
        let page = store.inbound.search(&InboundMessageQuery::of_tenant(TENANT_A)).await.expect("readable");
        assert_eq!(only(page.items).id, fresh.id);
        assert_eq!(store.stored_number("queue.db", "SELECT count(*) FROM inbound_message_raw"), 1);
    }

    async fn the_recipients_of_one_transaction_are_one_command(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let before = commands_of(&store, "queue").await;
        let received = [0, 1].map(|_| inbound(&store, &domain, InboundActionKind::Store, START));
        store.inbound.accept(received.to_vec()).await.expect("the mail is accepted");
        assert_eq!(commands_of(&store, "queue").await, before + 1);
        assert_eq!(store.rows_in("inbound_message").await, 2);
    }
}
