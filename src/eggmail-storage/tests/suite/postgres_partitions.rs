use std::time::Duration;

use eggmail_storage::records::{
    AcceptedMessage, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, IntakeResult, MessageQuery,
};
use eggmail_storage::{Storage, StorageErrorKind, instants};
use eggmail_testkit::accelerated;
use time::OffsetDateTime;
use tokio_postgres::Client;
use uuid::Uuid;

use crate::harness::{DAY, MINUTE, START, TENANT_A, TestStore, only, together};
use crate::postgres_support::{
    CONTENT_TABLES, METADATA_TABLES, database, history_tables, partition, partitions_of, report_of, run, table_exists,
    value, values, waiting_detach, with_pool,
};

const METADATA_DAYS: u32 = 12;
const CONTENT_DAYS: u32 = 6;
const SECOND: Duration = Duration::from_secs(1);
const LONG_LIFETIME: Duration = Duration::from_secs(400 * 24 * 60 * 60);
const MISSING_PARTITION_TRIGGER: &str = "CREATE SEQUENCE failed_inserts; \
    CREATE TABLE inserting_backend (number bigint, pid int); CREATE SEQUENCE first_backend; CREATE SEQUENCE second_backend; \
    CREATE FUNCTION fail_as_missing_partition() RETURNS trigger LANGUAGE plpgsql AS $$ \
    DECLARE number bigint := nextval('failed_inserts'); BEGIN \
    IF number = 1 THEN PERFORM setval('first_backend', pg_backend_pid()); END IF; \
    IF number = 2 THEN PERFORM setval('second_backend', pg_backend_pid()); END IF; \
    IF number <= {failures} THEN RAISE EXCEPTION 'no partition of relation \"message_event\" found for row' \
    USING ERRCODE = 'check_violation'; END IF; \
    INSERT INTO inserting_backend VALUES (number, pg_backend_pid()); RETURN NEW; END $$; \
    CREATE TRIGGER fail_as_missing_partition BEFORE INSERT ON message_event \
    FOR EACH ROW EXECUTE FUNCTION fail_as_missing_partition();";
const LEFTOVERS: &str = "SELECT relname::text FROM pg_class WHERE relkind = 'r' \
    AND relnamespace = 'public'::regnamespace AND NOT relispartition \
    AND relname ~ '^message_(index|recipient|event|content|raw_retained)_p[0-9]{8}$' ORDER BY 1";

fn day(number: u32) -> OffsetDateTime {
    START + number * DAY
}

fn message_of_day(store: &TestStore, received_at: OffsetDateTime, recipient: &str) -> AcceptedMessage {
    AcceptedMessage { expires_at: received_at + LONG_LIFETIME, ..store.message_at(received_at, &[recipient]) }
}

fn delivered(store: &TestStore, delivery: &ClaimedDelivery) -> DeliveryAttempt {
    store.attempt(delivery, DeliveryOutcome::Delivered)
}

async fn record_all(store: &TestStore, storage: &Storage, claimed: &[ClaimedDelivery]) {
    let recorded =
        together(claimed.iter().map(|delivery| storage.queue.record_attempt(delivered(store, delivery)))).await;
    for result in recorded {
        result.expect("the attempt is recorded");
    }

    let left = storage.queue.statistics().await.expect("the queue is readable");
    assert_eq!((left.queued, left.leased, left.deferred), (0, 0, 0));
}

async fn with_short_retention(store: TestStore) -> TestStore {
    store
        .reopen_with(|options| {
            options.retention.metadata_days = METADATA_DAYS;
            options.content.retention_days = CONTENT_DAYS;
        })
        .await
}

async fn read_in_long_transaction(client: &Client, partition: &str) {
    run(client, &format!("BEGIN ISOLATION LEVEL REPEATABLE READ; SELECT count(*) FROM {partition}")).await;
}

async fn fail_event_inserts(client: &Client, failures: i64) {
    run(client, &MISSING_PARTITION_TRIGGER.replace("{failures}", &failures.to_string())).await;
}

run_on! { no_partition_exists_without_history, store, {
    let client = database(&store).connect().await;
    store.accept(store.message()).await;
    store.record(&store.claim_one().await, DeliveryOutcome::Delivered).await;
    let reports = store.maintain().await;
    assert!(reports.iter().all(|report| report.job != "partitions.create"));
    for table in history_tables() {
        assert!(partitions_of(&client, table).await.is_empty(), "{table}");
        assert_eq!(value::<i64>(&client, &format!("SELECT count(*) FROM {table}")).await, 0, "{table}");
    }
}, postgres: Postgres, StatsOnly; }

on_postgres_store! {
    async fn a_start_creates_the_partitions_of_yesterday_today_and_the_days_ahead(store) {
        let client = database(&store).connect().await;
        for table in history_tables() {
            let expected = [START - DAY, START, START + DAY].map(|at| partition(table, at));
            assert_eq!(partitions_of(&client, table).await, expected);
        }
    }

    async fn maintenance_creates_the_partitions_of_new_days_once(store) {
        let client = database(&store).connect().await;
        store.clock.advance(3 * DAY);
        assert_eq!(report_of(&store.maintain().await, "partitions.create").rows, 15);
        assert!(partitions_of(&client, "message_event").await.contains(&partition("message_event", day(4))));
        assert_eq!(report_of(&store.maintain().await, "partitions.create").rows, 0);
    }

    async fn a_message_of_a_day_without_a_partition_creates_it(store) {
        let client = database(&store).connect().await;
        let message = store.accept(store.message_at(day(3), &["a@example.org"])).await;
        assert!(partitions_of(&client, "message_index").await.contains(&partition("message_index", day(3))));
        assert!(store.detail(message.message_id).await.is_some());
    }

    async fn a_dropped_partition_comes_back_with_the_next_message(store) {
        let client = database(&store).connect().await;
        for table in history_tables() {
            run(&client, &format!("DROP TABLE {}", partition(table, START))).await;
        }

        let message = store.accept(store.message()).await;
        assert!(store.detail(message.message_id).await.is_some());
        assert!(partitions_of(&client, "message_index").await.contains(&partition("message_index", START)));
    }

    async fn expired_partitions_are_dropped_and_their_rows_reported(store) {
        let client = database(&store).connect().await;
        let old = store.accept(store.message()).await;
        store.clock.advance(10 * DAY);
        store.accept(store.message()).await;
        let reports = store.maintain().await;
        assert!(report_of(&reports, "retention.content").rows >= 1);
        assert_eq!(report_of(&reports, "analyze.history").rows, 5);
        assert!(!table_exists(&client, &partition("message_content", START)).await);
        assert!(table_exists(&client, &partition("message_index", START)).await);

        store.clock.advance(25 * DAY);
        let reports = store.maintain().await;
        assert_eq!(report_of(&reports, "retention.metadata").rows, 3);
        for table in METADATA_TABLES {
            assert!(!table_exists(&client, &partition(table, START)).await, "{table}");
        }

        assert!(store.detail(old.message_id).await.is_none());
    }

    async fn a_default_partition_is_kept(store) {
        let client = database(&store).connect().await;
        run(&client, "CREATE TABLE message_event_default PARTITION OF message_event DEFAULT").await;
        let message = store.accept(store.message()).await;
        store.clock.advance(2 * DAY);
        store.maintain().await;
        assert!(store.detail(message.message_id).await.is_some());
        assert!(table_exists(&client, &partition("message_event", START)).await);

        store.clock.advance(40 * DAY);
        store.maintain().await;
        let left = partitions_of(&client, "message_event").await;
        assert!(!left.contains(&partition("message_event", START)));
        assert!(left.iter().any(|name| name == "message_event_default"));
    }

    async fn an_interrupted_detach_is_finished_by_the_next_run(store) {
        let (reader, observer) = (database(&store).connect().await, database(&store).connect().await);
        store.accept(store.message()).await;
        let held = partition("message_event", START);
        read_in_long_transaction(&reader, &held).await;
        store.clock.advance(40 * DAY);
        let (interrupted, ()) = tokio::join!(store.maintenance.run(store.now()), async {
            let process_id = waiting_detach(&observer).await;
            assert!(value::<bool>(&observer, &format!("SELECT pg_cancel_backend({process_id})")).await);
        });
        assert!(interrupted.is_err());
        let pending = "SELECT inhrelid::regclass::text FROM pg_inherits WHERE inhdetachpending";
        assert_eq!(values::<String>(&observer, pending).await, [held.as_str()]);

        run(&reader, "ROLLBACK").await;
        store.maintain().await;
        assert!(!table_exists(&observer, &held).await);
        assert!(!table_exists(&observer, &partition("message_event", day(1))).await);
        assert!(values::<String>(&observer, LEFTOVERS).await.is_empty());
    }

    async fn a_job_running_on_another_node_is_reported_as_skipped(store) {
        let store = store
            .reopen_with(|options| {
                options.retention.metadata_days = 5;
                options.content.retention_days = 30;
            })
            .await;
        let other = store.open_another(|_| {}).await;
        let (reader, observer) = (database(&store).connect().await, database(&store).connect().await);
        read_in_long_transaction(&reader, &partition("message_event", START)).await;
        store.clock.advance(20 * DAY);
        let (first, second) = tokio::join!(store.maintenance.run(store.now()), async {
            waiting_detach(&observer).await;
            let reports = other.maintenance.run(store.now()).await;
            run(&reader, "ROLLBACK").await;
            reports.expect("maintenance runs")
        });
        let skipped = Some("skipped: another node is running this job");
        assert_eq!(report_of(&second, "retention.metadata").detail.as_deref(), skipped);
        assert_ne!(report_of(&second, "retention.content").detail.as_deref(), skipped);
        let first = first.expect("maintenance runs");
        assert_eq!(report_of(&first, "retention.metadata").detail.as_deref(), Some("9 partitions detached and dropped"));
        other.close().await;
    }

    async fn two_nodes_create_the_same_partitions_at_once(store) {
        let other = store.open_another(|_| {}).await;
        let accepted = together((0..12_u32).map(|number| {
            let storage = if number % 2 == 0 { &store.storage } else { &other };
            storage.queue.accept(store.message_at(day(20 + number / 2 % 2), &["a@example.org"]))
        }));
        assert!(accepted.await.iter().all(|result| result.as_ref().is_ok_and(IntakeResult::is_accepted)));
        let query = MessageQuery { from: Some(day(19)), limit: 50, ..MessageQuery::default() };
        assert_eq!(store.history.search(&query).await.expect("the history is readable").items.len(), 12);
        other.close().await;
    }

    async fn partitions_follow_the_retention_over_many_days(store) {
        let store = with_short_retention(store).await;
        let client = database(&store).connect().await;
        let mut sent: Vec<(Uuid, OffsetDateTime)> = Vec::new();
        for today in 0..u32::try_from(accelerated::scaled(30)).expect("a reasonable number of days") {
            let recipient = format!("u{today}@example.org");
            let message = message_of_day(&store, store.now(), &recipient);
            let message = store.accept(AcceptedMessage { retain_raw: today % 2 == 0, ..message }).await;
            sent.push((message.message_id, message.received_at));
            store.record(&store.claim_one().await, DeliveryOutcome::Delivered).await;
            for report in store.maintain().await {
                assert!(!report.detail.is_some_and(|detail| detail.starts_with("skipped")), "{}", report.job);
            }

            for (tables, kept_days) in [(&METADATA_TABLES[..], METADATA_DAYS), (&CONTENT_TABLES[..], CONTENT_DAYS)] {
                let first_day = (START - DAY).max(day(today) - kept_days * DAY);
                for table in tables {
                    let days = instants::day_number(first_day)..=instants::day_number(day(today + 1));
                    let expected: Vec<String> = days.map(|day| partition(table, instants::day_start(day))).collect();
                    assert_eq!(partitions_of(&client, table).await, expected, "{table} on day {today}");
                }
            }

            assert!(values::<String>(&client, LEFTOVERS).await.is_empty());
            for (message_id, received_at) in sent.iter().rev().take(15) {
                let is_kept = store.now() < *received_at + METADATA_DAYS * DAY;
                assert_eq!(store.detail(*message_id).await.is_some(), is_kept, "{received_at} on day {today}");
            }

            store.clock.advance(DAY);
        }
    }

    async fn a_partition_detached_but_never_dropped_is_dropped_later(store) {
        let store = with_short_retention(store).await;
        let client = database(&store).connect().await;
        let old = store.accept(store.message()).await;
        for table in history_tables() {
            run(&client, &format!("ALTER TABLE {table} DETACH PARTITION {}", partition(table, START))).await;
        }

        assert_eq!(values::<String>(&client, LEFTOVERS).await.len(), 5);
        store.clock.advance(15 * DAY);
        assert_eq!(report_of(&store.maintain().await, "retention.metadata").rows, 3);
        assert!(values::<String>(&client, LEFTOVERS).await.is_empty());
        assert!(store.detail(old.message_id).await.is_none());

        let fresh = store.accept(store.message()).await;
        store.clock.advance(DAY);
        store.maintain().await;
        assert!(store.detail(fresh.message_id).await.is_some());
    }

    async fn replicas_that_clean_up_together_drop_every_partition_once(store) {
        let store = with_short_retention(store).await;
        let client = database(&store).connect().await;
        let (second, third) = (store.open_another(|_| {}).await, store.open_another(|_| {}).await);
        for round in 0..accelerated::scaled(3) {
            for number in 0..10_u32 {
                store.accept(message_of_day(&store, store.now() + number * DAY, "old@example.org")).await;
            }

            store.clock.advance((10 + METADATA_DAYS + 1) * DAY);
            let kept = store.accept(message_of_day(&store, store.now(), "kept@example.org")).await.message_id;
            let expired: i64 = value(
                &client,
                "SELECT (SELECT count(*) FROM message_index) + (SELECT count(*) FROM message_recipient) \
                 + (SELECT count(*) FROM message_event) - 3",
            )
            .await;
            let replicas = [&store.storage, &second, &third];
            let runs = together(replicas.into_iter().map(|replica| replica.maintenance.run(store.now()))).await;
            let dropped: u64 = runs
                .into_iter()
                .map(|run| report_of(&run.expect("maintenance runs"), "retention.metadata").rows)
                .sum();
            assert_eq!(i64::try_from(dropped).expect("few rows"), expired, "round {round}");
            for table in METADATA_TABLES {
                let oldest = partition(table, store.now() - METADATA_DAYS * DAY);
                assert!(partitions_of(&client, table).await.iter().all(|name| *name >= oldest), "{table}");
            }

            assert!(values::<String>(&client, LEFTOVERS).await.is_empty());
            assert!(store.detail(kept).await.is_some());
        }

        second.close().await;
        third.close().await;
    }

    async fn many_callers_share_a_small_pool_while_partitions_are_created(store) {
        let messages: Vec<AcceptedMessage> = (0..64_u32)
            .map(|number| {
                let received_at = day(15 + number % 16) + number * SECOND;
                message_of_day(&store, received_at, &format!("u{number}@example.org"))
            })
            .collect();
        let small = with_pool(&store, 4).await;
        for accepted in together(messages.iter().map(|message| small.queue.accept(message.clone()))).await {
            assert!(accepted.expect("the message is accepted").is_accepted());
        }

        store.clock.advance(32 * DAY);
        let owners: Vec<String> = (0..64).map(|number| format!("worker-{number}")).collect();
        let claims = together(owners.iter().map(|owner| small.queue.claim(owner, 2, store.now(), 5 * MINUTE))).await;
        let claimed: Vec<ClaimedDelivery> =
            claims.into_iter().flat_map(|claim| claim.expect("deliveries are claimed")).collect();
        assert_eq!(claimed.len(), 64);

        let recorder = with_pool(&store, 4).await;
        record_all(&store, &recorder, &claimed).await;
        assert_eq!(store.status(messages[0].message_id).await.as_deref(), Some("delivered"));
        small.close().await;
        recorder.close().await;
    }

    async fn concurrent_reports_bring_back_the_partitions_they_need(store) {
        let client = database(&store).connect().await;
        for number in 0..48_u32 {
            let received_at = day(10 + number % 12) + number * SECOND;
            store.accept(message_of_day(&store, received_at, &format!("u{number}@example.org"))).await;
        }

        store.clock.advance(25 * DAY);
        let claimed = store.claim().await;
        assert_eq!(claimed.len(), 48);
        for number in 10..22 {
            for table in history_tables() {
                run(&client, &format!("DROP TABLE {}", partition(table, day(number)))).await;
            }
        }

        let recorder = with_pool(&store, 4).await;
        record_all(&store, &recorder, &claimed).await;
        assert_eq!(value::<i64>(&client, "SELECT count(*) FROM message_event").await, 48);
        recorder.close().await;
    }

    async fn a_pool_of_one_connection_is_enough_to_create_a_partition(store) {
        let client = database(&store).connect().await;
        let message = store.accept(message_of_day(&store, day(17), "a@example.org")).await;
        store.clock.advance(17 * DAY);
        let claimed = store.claim().await;
        run(&client, &format!("DROP TABLE {}", partition("message_event", day(17)))).await;
        let single = with_pool(&store, 1).await;
        record_all(&store, &single, &claimed).await;
        assert_eq!(store.status(message.message_id).await.as_deref(), Some("delivered"));
        single.close().await;
    }

    async fn a_partition_is_created_beside_an_open_writer(store) {
        let writer = database(&store).connect().await;
        let today = instants::day_number(START);
        run(
            &writer,
            &format!(
                "BEGIN; INSERT INTO message_event (day, message_id, event_id, tenant_id, type, at) VALUES \
                 ({today}, gen_random_uuid(), gen_random_uuid(), '{TENANT_A}', 0, now())"
            ),
        )
        .await;
        let accepted = store.accept(store.message_at(day(40), &["a@example.org"]));
        tokio::time::timeout(MINUTE, accepted).await.expect("the writer blocks nobody");
        run(&writer, "ROLLBACK").await;
    }

    async fn a_partition_still_missing_is_tried_again_on_a_new_connection(store) {
        let client = database(&store).connect().await;
        store.accept(store.message()).await;
        let claimed = store.claim_one().await;
        fail_event_inserts(&client, 2).await;
        let single = with_pool(&store, 1).await;
        single.queue.record_attempt(delivered(&store, &claimed)).await.expect("the third attempt succeeds");
        assert_eq!(value::<i64>(&client, "SELECT last_value FROM failed_inserts").await, 3);
        let first: i64 = value(&client, "SELECT last_value FROM first_backend").await;
        let second: i64 = value(&client, "SELECT last_value FROM second_backend").await;
        let third = only(values::<i32>(&client, "SELECT pid FROM inserting_backend").await);
        assert_eq!(first, second);
        assert_ne!(second, i64::from(third));
        assert!(store.claim_at(store.now() + 5 * MINUTE).await.is_empty());
        single.close().await;
    }

    async fn a_partition_that_never_appears_fails_after_three_attempts(store) {
        let client = database(&store).connect().await;
        store.accept(store.message()).await;
        let claimed = store.claim_one().await;
        fail_event_inserts(&client, i64::MAX).await;
        let single = with_pool(&store, 1).await;
        let failure = single.queue.record_attempt(delivered(&store, &claimed)).await.expect_err("no partition appears");
        assert_eq!(failure.kind(), StorageErrorKind::MissingPartition);
        assert_eq!(value::<i64>(&client, "SELECT last_value FROM failed_inserts").await, 3);
        assert_eq!(store.queue_statistics().await.leased, 1);
        single.close().await;
    }
}
