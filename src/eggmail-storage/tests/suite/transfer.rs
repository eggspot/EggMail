use std::collections::BTreeMap;

use eggmail_core::{SecretPurpose, ids};
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{
    AcceptedMessage, CollectionKind, CounterScope, CounterWindow, DashboardRole, DeliveryAttempt, DeliveryOutcome,
    Domain, DomainBytes, IdempotencyKey, InboundActionKind, InboundClaimLimits, InboundMessageQuery, ItemCondition,
    MailContact, MailFolderRole, MailQuery, MailboxMember, MailboxPermission, NewMailMessage, QueueStatistics, Setting,
    StatCounter, StatKey, SwitchRole, SwitchStage, SwitchState, TlsPolicyLevel, UsageSnapshot, WebhookAttemptResult,
};
use eggmail_storage::transfer::{ChunkOutcome, TransferChunk, TransferRow, TransferTable};
use eggmail_storage::{Part, StorageError, StorageErrorKind, instants};
use uuid::Uuid;

use crate::company::{
    audit_entry, collection, collection_item, company_rule, dmarc_observation, dmarc_report, identity_provider,
    legal_hold, mail_group, member_of, push_subscription, recovery_code, second_factor, sender_rule, sending_address,
    share, user_preference,
};
use crate::configuration::{
    acme_account, api_key, certificate, dkim_key, object_key, policy, renewal, route, smtp_credential, suppression,
    tenant, verp_key,
};
use crate::harness::{DAY, HOUR, Kind, MINUTE, START, TENANT_A, TENANT_B, TestStore, draft, only, sorted};
use crate::inbound::{add_receiving_domain, inbound, route as inbound_route, settings, to_webhook};
use crate::mail::{TestMailbox, new_message};
use crate::mail_upkeep::{activity, approval, fill_personal_mail, upload};
use crate::mailboxes::{
    add_mailbox, admin_api_key, connection, gateway_connection, gateway_link, import, oauth_client, signature,
};
use crate::runtime_state::{bucket, check, counter};
use crate::sent_mail::failed_outcome;
use crate::users::{access_token, add_user, app_password, login, session};
use crate::webhooks::answered;

const SWITCH: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_00aa);

const ONLY_ON_POSTGRES: [&str; 3] = ["auth_failure", "replica_heartbeat", "replica_signal"];
const NOT_TRANSFERRED: [&str; 14] = [
    "encryption_key",
    "gateway_link_request",
    "lease",
    "oauth_code",
    "object_deletion_history",
    "object_deletion_mail",
    "object_deletion_queue",
    "pending_sign_in",
    "switch_state",
    "transfer_chunk_config",
    "transfer_chunk_history",
    "transfer_chunk_mail",
    "transfer_chunk_queue",
    "transfer_chunk_stats",
];

fn table(name: &str) -> &'static TransferTable {
    TransferTable::named(name).unwrap_or_else(|| panic!("{name} is not transferred"))
}

fn tables_of(store: &TestStore) -> Vec<&'static TransferTable> {
    TransferTable::all().iter().filter(|table| store.transfer.has_part(table.part())).collect()
}

async fn read_all(store: &TestStore, table: &'static TransferTable, day: Option<i64>) -> Vec<TransferRow> {
    let mut rows: Vec<TransferRow> = Vec::new();
    loop {
        let page = store.transfer.read_page(table, day, rows.last()).await;
        let page = page.unwrap_or_else(|error| panic!("{} is not readable: {error}", table.name()));
        if page.is_empty() {
            return rows;
        }

        rows.extend(page);
    }
}

fn canonical(table: &TransferTable, rows: &[TransferRow]) -> Vec<String> {
    rows.iter().map(|row| table.canonical(row).expect("the row is written")).collect()
}

fn through_json(table: &TransferTable, row: &TransferRow) -> TransferRow {
    let json = table.to_json(row).expect("the row is written");
    let mut copy = table.row_of_json(&json).unwrap_or_else(|error| panic!("{} {json}: {error}", table.name()));
    if let Some(body) = table.body(row) {
        table.set_body(&mut copy, body.to_vec());
    }

    copy
}

async fn export(store: &TestStore, table: &'static TransferTable) -> Vec<TransferRow> {
    read_all(store, table, None).await.iter().map(|row| through_json(table, row)).collect()
}

fn chunk(table: &'static TransferTable, checksum: &str, holds_rows: bool) -> TransferChunk {
    TransferChunk {
        switch_id: SWITCH,
        table,
        chunk_id: format!("{}.00001.ndjson", table.name()),
        checksum: checksum.to_owned(),
        holds_rows,
    }
}

async fn apply(store: &TestStore, chunk: &TransferChunk, rows: &[TransferRow]) -> Result<ChunkOutcome, StorageError> {
    store.transfer.apply_chunk(chunk.clone(), rows.to_vec()).await
}

async fn import_rows(store: &TestStore, table: &'static TransferTable, rows: &[TransferRow], holds_rows: bool) {
    let applied = apply(store, &chunk(table, "c0ffee", holds_rows), rows).await;
    let applied = applied.unwrap_or_else(|error| panic!("{} is not imported: {error}", table.name()));
    assert_eq!(applied, ChunkOutcome::Applied);
}

async fn discard(store: &TestStore) {
    store.transfer.discard_imported(SWITCH).await.expect("the rows are discarded");
}

async fn non_empty_tables(store: &TestStore) -> Vec<&'static str> {
    store.transfer.non_empty_tables().await.expect("the tables are readable")
}

async fn hold(store: &TestStore) -> u64 {
    store.transfer.hold_queue(SWITCH).await.expect("the queue is held")
}

async fn release(store: &TestStore) -> u64 {
    store.transfer.release_queue(SWITCH).await.expect("the queue is released")
}

async fn held_rows(store: &TestStore) -> i64 {
    store.transfer.count_held_rows(SWITCH).await.expect("the held rows are counted")
}

async fn claim_expired(store: &TestStore) -> usize {
    let far_ahead = store.now() + 30 * DAY;
    store.queue.claim_expired("reaper", 10, far_ahead).await.expect("the queue is readable").len()
}

async fn claim_inbound(store: &TestStore, owner: &str) -> Vec<Uuid> {
    let limits = InboundClaimLimits::default();
    let claimed = store.inbound.claim_actions(owner, 10, store.now(), MINUTE, &limits).await;
    claimed.expect("the actions are readable").into_iter().map(|action| action.message.id).collect()
}

fn state(role: SwitchRole, stage: SwitchStage) -> SwitchState {
    SwitchState { switch_id: SWITCH, role, stage, updated_at: START, detail: Some("a test".to_owned()) }
}

async fn set_state(store: &TestStore, role: SwitchRole, stage: SwitchStage) {
    store.transfer.set_state(&state(role, stage)).await.expect("the state is saved");
}

async fn fill(store: &TestStore) {
    fill_configuration(store).await;
    fill_statistics(store).await;
    fill_queue(store).await;
    fill_mail(store).await;
    store.flush().await;
}

async fn fill_configuration(store: &TestStore) {
    let config = &store.config;
    let saved = "the configuration is saved";
    let domain = add_receiving_domain(store, TENANT_A, "example.com").await;
    config.upsert_tenant(&tenant(TENANT_B, "Beta")).await.expect(saved);
    config.add_api_key(&api_key()).await.expect(saved);
    config.add_admin_api_key(&admin_api_key()).await.expect(saved);
    config.upsert_smtp_credential(&smtp_credential()).await.expect(saved);
    config.add_dkim_key(&dkim_key(domain.id, "s1", true, START)).await.expect(saved);
    config.add_verp_keys(&[verp_key(1, None)]).await.expect(saved);
    config.add_object_encryption_key(&object_key(1)).await.expect(saved);
    for address in ["gone@example.org", "ü@example.org"] {
        config.add_suppression(&suppression(TENANT_A, address)).await.expect(saved);
    }

    for (key, tenant_id) in [("limits", None), ("brand", Some(TENANT_A))] {
        let value_json = r#"{"name":"Ä\u0001"}"#.to_owned();
        let setting = Setting { key: key.to_owned(), tenant_id, value_json, updated_at: START };
        config.set_setting(&setting).await.expect(saved);
    }

    config.upsert_tls_policy(&policy("*.partner.example", TlsPolicyLevel::Verify)).await.expect(saved);
    config.upsert_certificate(&certificate("default")).await.expect(saved);
    config.upsert_acme_account(&acme_account("https://acme.example/dir")).await.expect(saved);
    config.upsert_acme_renewal(&renewal("default")).await.expect(saved);
    let checks = [check(store, domain.id, "spf", "ok", Some("v=spf1 -all"))];
    config.replace_domain_record_checks(domain.id, &checks).await.expect(saved);
    config.add_tls_report_buckets(&[bucket(20_000, "example.org", 1, "{}")]).await.expect(saved);
    let counters = [counter(CounterScope::Tenant, CounterWindow::Hour, 100, 7)];
    config.add_sending_counters(&counters, 0, 0).await.expect(saved);
    config.upsert_inbound_settings(&settings(store, &domain)).await.expect(saved);
    let endpoint = store.add_endpoint(TENANT_A, true, &["*"]).await;
    let hook = to_webhook(inbound_route(&domain, "hook", 10), endpoint);
    config.upsert_inbound_route(&hook).await.expect(saved);

    let user = add_user(store, "anna", DashboardRole::Member).await.id;
    config.replace_external_login(&login(user, "anna-1")).await.expect(saved);
    config.add_dashboard_session(&session(user, 1, HOUR)).await.expect(saved);
    config.add_app_password(&app_password(user, 1)).await.expect(saved);
    config.add_access_token(&access_token(user, 1)).await.expect(saved);
    config.upsert_agent_connection(&connection(user, "Assistant")).await.expect(saved);
    config.upsert_oauth_client(&oauth_client("client-1")).await.expect(saved);
    let link = gateway_link(user);
    store.link_server(&link, "laptop@example.com").await;
    let linked_domain = Domain { id: ids::new_id(), name: "example.net".to_owned(), ..domain.clone() };
    let gateway = gateway_connection(linked_domain.id);
    config.add_gateway_connection(&gateway, &linked_domain, &route("relay", 10)).await.expect(saved);
    let mailbox = add_mailbox(store, "anna@example.com", &["hello@example.com"]).await;
    let permission = MailboxPermission::Manage;
    let member = MailboxMember { mailbox_id: mailbox.id, user_id: user, permission, created_at: START };
    config.set_mailbox_member(&member).await.expect(saved);
    config.set_mailbox_signature(&signature(mailbox.id)).await.expect(saved);
    config.add_mail_import(&import(mailbox.id), None).await.expect(saved);
    let snapshot = UsageSnapshot {
        day: instants::day_number(START),
        tenant_id: TENANT_A,
        domain_id: domain.id,
        mailbox_id: mailbox.id,
        mailbox_bytes: 1,
        inbound_bytes: 2,
        history_bytes: 3,
        message_count: 4,
    };
    config.save_usage_snapshots(&[snapshot]).await.expect(saved);
    let counted = DomainBytes { tenant_id: TENANT_A, domain_id: Some(domain.id), bytes: 5 };
    config.replace_history_usage(snapshot.day, &[counted]).await.expect(saved);
    fill_company(store, domain.id, user).await;
}

async fn fill_company(store: &TestStore, domain_id: Uuid, user_id: Uuid) {
    let (config, saved) = (&store.config, "the company is saved");
    config.add_second_factor(&second_factor(user_id, 1), &[recovery_code(user_id, 1)]).await.expect(saved);
    config.set_identity_provider(&identity_provider(TENANT_A)).await.expect(saved);
    config.add_audit_entry(&audit_entry(Some(TENANT_A), "people.add", START)).await.expect(saved);
    config.set_sender_rule(&sender_rule(None, "shop.example", false)).await.expect(saved);
    config.set_company_rule(&company_rule("Footer", 1)).await.expect(saved);
    let group = mail_group(domain_id, "team@example.com");
    config.set_mail_group(&group, Some(&[member_of(&group, "bob@example.org")])).await.expect(saved);
    config.add_legal_hold(&legal_hold(vec![ids::new_id(), ids::new_id()])).await.expect(saved);
    let (report, rows) = dmarc_report(domain_id, "r-1");
    assert!(config.add_dmarc_report(&report, &rows).await.expect(saved));
    config.count_dmarc_observations(&[dmarc_observation(20_000, "192.0.2.1", 3)]).await.expect(saved);
    config.add_push_subscription(&push_subscription(user_id, 1), 20).await.expect(saved);
    config.set_user_preference(&user_preference(user_id)).await.expect(saved);
    config.set_sending_address(&sending_address("192.0.2.9")).await.expect(saved);
    let calendar = collection(user_id, CollectionKind::Calendar);
    config.set_collection(&calendar).await.expect(saved);
    let item = collection_item(&calendar, "one.ics", START);
    config.put_item(&item, ItemCondition::Always).await.expect(saved);
    config.set_collection_shares(calendar.id, &[share(&calendar, ids::new_id(), true)]).await.expect(saved);
}

async fn fill_statistics(store: &TestStore) {
    let series = StatKey {
        hour_start: store.now() - 2 * DAY,
        tenant_id: TENANT_A,
        sending_domain: "example.com".to_owned(),
        recipient_domain: "example.org".to_owned(),
    };
    store.statistics.add(series, StatCounter::Delivered, 5);
    store.flush().await;
    store.maintain().await;
}

async fn fill_queue(store: &TestStore) {
    store.accept(AcceptedMessage { retain_raw: true, ..store.message_to(&["r@example.org"]) }).await;
    let delivery = store.claim_one().await;
    let webhook_events = vec![draft("message.delivered")];
    let attempt = store.attempt(&delivery, DeliveryOutcome::Delivered);
    store.record_attempt(DeliveryAttempt { webhook_events, ..attempt }).await;
    let sent = only(store.claim_webhooks().await);
    let answer = answered(sent.id, store.now(), 200);
    let completed = store.webhooks.complete(sent.id, &answer, WebhookAttemptResult::Delivered).await;
    completed.expect("the result is recorded");
    store.webhooks.enqueue(TENANT_A, &draft("message.bounced"), store.now()).await.expect("the event is queued");

    let fingerprint = Some("fp-123".to_owned());
    let idempotency = Some(IdempotencyKey { key: "idem-1".to_owned(), fingerprint, lifetime: None });
    let two = store.message_to(&["a@example.org", "b@example.net"]);
    store.accept(AcceptedMessage { idempotency, headers_utf8: true, ..two }).await;
    let large = store.message_to(&["c@example.org"]);
    store.accept(AcceptedMessage { raw: store.raw(40_000), sending_domain_id: Some(ids::new_id()), ..large }).await;
    store.accept(AcceptedMessage { tenant_id: TENANT_B, ..store.message_to(&["d@example.org"]) }).await;
    let claimed = store.claim().await;
    assert_eq!(claimed.len(), 4);
    let failed = failed_outcome(store, "e@example.org");
    store.queue.add_sent_mail_outcome(&failed).await.expect("the outcome is saved");
    store.defer(&claimed[0], store.now() + 10 * MINUTE).await;
    store.queue.release_owned_leases("worker-1").await.expect("the leases are released");

    let domain = store.config.find_domain("example.com").await.expect("readable").expect("the domain exists");
    let kinds = [InboundActionKind::Webhook, InboundActionKind::Store, InboundActionKind::Discard];
    let received = kinds.map(|kind| inbound(store, &domain, kind, store.now()));
    store.inbound.accept(received.to_vec()).await.expect("the mail is accepted");
}

async fn fill_mail(store: &TestStore) {
    let mailbox = store.config.mailbox_by_address("anna@example.com").await.expect("readable");
    let mailbox = TestMailbox { store, id: mailbox.expect("the mailbox exists").id };
    let written_to = vec![MailContact { address: "bob@example.org".to_owned(), name: Some("Bob".to_owned()) }];
    mailbox.add(NewMailMessage { written_to, ..mailbox.message("Báo cáo") }).await;
    let moved = mailbox.add_one("Moved").await;
    mailbox.move_to(&[moved.id], MailFolderRole::Archive).await;
    let gone = mailbox.add_one("Gone").await;
    mailbox.delete(&[gone.id]).await;
    store.mail.add_upload(upload(mailbox.id, store.now())).await.expect("the upload is saved");
    store.mail.add_approval(approval(mailbox.id, store.now())).await.expect("the request is saved");
    store.mail.add_agent_activity(activity(ids::new_id(), "send", START)).await.expect("the activity is saved");
    fill_personal_mail(store, &mailbox).await;
}

async fn stored_table_names(store: &TestStore) -> Vec<String> {
    if let Some(database) = &store.database {
        let client = database.connect().await;
        let sql = "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' AND tablename !~ '_p([0-9]{2}|[0-9]{8})$'";
        let rows = client.query(sql, &[]).await.expect("the catalog is readable");
        return rows.iter().map(|row| row.get(0)).filter(|name| name != "eggmail_schema_version").collect();
    }

    let mut names = Vec::new();
    for part in Part::ALL {
        let file = store.options.sqlite.data_directory.join(format!("{}.db", part.name()));
        let connection = rusqlite::Connection::open(&file).expect("the file opens");
        let sql = "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
            AND name NOT LIKE '%_fts' AND name NOT LIKE '%_fts_%'";
        let mut statement = connection.prepare(sql).expect("the catalog is readable");
        let found = statement.query_map([], |row| row.get::<_, String>(0)).expect("the catalog is readable");
        names.extend(found.map(|name| name.expect("a table has a name")));
    }

    names
}

on_persistent_stores! {
    async fn every_table_is_transferred_or_known_to_stay(store) {
        let transferred = TransferTable::all().iter().map(TransferTable::name);
        let of_backend = ONLY_ON_POSTGRES.into_iter().filter(|_| store.kind == Kind::Postgres);
        let known = sorted(transferred.chain(NOT_TRANSFERRED).chain(of_backend).map(str::to_owned));
        assert_eq!(sorted(stored_table_names(&store).await), known);
    }
}

on_every_store! {
    async fn every_table_of_a_filled_store_is_read(store) {
        fill(&store).await;
        for table in tables_of(&store) {
            let rows = read_all(&store, table, None).await.len();
            assert_eq!(store.rows_in(table.name()).await, rows as i64, "{}", table.name());
            assert!(rows > 0, "{} is not filled", table.name());
        }
    }

    async fn rows_keep_their_values_through_json(store) {
        fill(&store).await;
        for table in tables_of(&store) {
            let rows = read_all(&store, table, None).await;
            let copies: Vec<TransferRow> = rows.iter().map(|row| through_json(table, row)).collect();
            assert_eq!(canonical(table, &rows), canonical(table, &copies), "{}", table.name());
        }

        for broken in ["", "[]", "{\"id\":5}", "{\"unknown\":1}"] {
            let refused = table("tenant").row_of_json(broken).expect_err("the row is broken");
            assert_eq!(refused.kind(), StorageErrorKind::InvalidInput, "{broken}");
        }
    }

    async fn an_imported_copy_is_the_same_store(store) {
        fill(&store).await;
        let mut exported: BTreeMap<&str, Vec<TransferRow>> = BTreeMap::new();
        for table in tables_of(&store) {
            exported.insert(table.name(), export(&store, table).await);
        }

        discard(&store).await;
        assert!(non_empty_tables(&store).await.is_empty());
        for table in tables_of(&store) {
            import_rows(&store, table, &exported[table.name()], false).await;
        }

        for table in tables_of(&store) {
            let before = canonical(table, &exported[table.name()]);
            let after = canonical(table, &read_all(&store, table, None).await);
            if ["recent_event", "webhook_attempt"].contains(&table.name()) {
                assert_eq!(after, before, "{} keeps its order", table.name());
            } else {
                assert_eq!(sorted(after), sorted(before), "{}", table.name());
            }
        }

        let mailbox = store.config.mailbox_by_address("anna@example.com").await.expect("readable");
        let mailbox = TestMailbox { store: &store, id: mailbox.expect("the mailbox exists").id };
        let query = MailQuery { text: Some("bao cao".to_owned()), ..MailQuery::default() };
        let found = only(store.mail.search(mailbox.id, &query).await.expect("the search is answered").items);
        assert_eq!(found.subject.as_deref(), Some("Báo cáo"));
        assert_eq!(mailbox.add_one("Next").await.uid, 6);
        assert_eq!(store.claim().await.len(), 3);
    }

    async fn large_tables_are_read_in_pages(store) {
        let mailbox = TestMailbox::create(&store).await;
        let messages = (0..1100).map(|number| new_message(mailbox.id, &format!("Message {number}"), START)).collect();
        store.mail.add(messages).await.expect("the messages are stored");
        let table = table("mail_message");
        let first = store.transfer.read_page(table, None, None).await.expect("readable");
        let second = store.transfer.read_page(table, None, first.last()).await.expect("readable");
        let third = store.transfer.read_page(table, None, second.last()).await.expect("readable");
        assert_eq!((first.len(), second.len(), third.len()), (500, 500, 100));
        let mut all = canonical(table, &[first, second, third].concat());
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 1100);
    }

    async fn large_bodies_are_read_a_few_at_a_time(store) {
        let mailbox = TestMailbox::create(&store).await;
        for size in [6_000_000, 6_000_000, 6_000_000, 20_000_000] {
            store.clock.advance(MINUTE);
            mailbox.add(NewMailMessage { raw: store.raw(size), ..mailbox.message("Large") }).await;
        }

        let table = table("mail_body");
        let mut pages = Vec::new();
        let mut last = None;
        loop {
            let page = store.transfer.read_page(table, None, last.as_ref()).await.expect("readable");
            let Some(row) = page.last() else {
                break;
            };
            last = Some(row.clone());
            pages.push(page.len());
        }

        assert_eq!(pages, [2, 1, 1]);
    }

    async fn a_chunk_is_applied_once_and_never_with_another_checksum(store) {
        fill(&store).await;
        let table = table("tenant");
        let rows = export(&store, table).await;
        discard(&store).await;
        let first = chunk(table, "AA", false);
        for (checksum, expected) in [("AA", ChunkOutcome::Applied), ("aa", ChunkOutcome::AlreadyApplied)] {
            let repeated = TransferChunk { checksum: checksum.to_owned(), ..first.clone() };
            assert_eq!(apply(&store, &repeated, &rows).await.expect("the chunk is answered"), expected);
        }

        assert_eq!(store.rows_in("tenant").await, 2);
        let changed = TransferChunk { checksum: "BB".to_owned(), ..first.clone() };
        assert!(apply(&store, &changed, &rows).await.expect_err("the chunk changed").is_conflict());
        let applied = only(store.transfer.applied_chunks(SWITCH, Part::Config).await.expect("readable"));
        let recorded = (applied.chunk_id.as_str(), applied.table.as_str(), applied.rows, applied.checksum.as_str());
        assert_eq!(recorded, (first.chunk_id.as_str(), "tenant", 2, "AA"));
        assert_eq!((applied.switch_id, applied.applied_at), (SWITCH, store.now()));
        assert!(store.transfer.applied_chunks(ids::new_id(), Part::Config).await.expect("readable").is_empty());
    }

    async fn a_held_queue_is_exported_but_not_dispatched_until_released(store) {
        fill(&store).await;
        store.clock.advance(11 * MINUTE);
        let held = hold(&store).await;
        assert_eq!(held, 4 + 2 + 1, "deliveries, webhook events and the waiting inbound action");
        assert_eq!(held_rows(&store).await, held as i64);
        assert_eq!(store.transfer.count_held_rows(ids::new_id()).await.expect("readable"), 0);
        assert!(store.claim().await.is_empty());
        assert_eq!(claim_expired(&store).await, 0);
        assert!(store.claim_webhooks().await.is_empty());
        assert!(claim_inbound(&store, "after-hold").await.is_empty());
        for name in ["delivery_queue", "webhook_outbox", "inbound_message"] {
            let rows = read_all(&store, table(name), None).await;
            assert!(!rows.is_empty(), "{name}");
            for row in &rows {
                let json = table(name).to_json(row).expect("the row is written");
                assert!(!json.contains("transfer"), "{name}: {json}");
            }
        }

        assert_eq!(release(&store).await, held);
        assert_eq!(held_rows(&store).await, 0);
        assert_eq!(store.claim().await.len(), 4);
        assert_eq!(store.claim_webhooks().await.len(), 1);
        assert_eq!(claim_inbound(&store, "after-release").await.len(), 1);
    }

    async fn imported_mail_waits_until_it_is_released(store) {
        fill(&store).await;
        let mut exported = Vec::new();
        for name in ["message_spool", "delivery_queue", "inbound_message", "inbound_message_raw"] {
            exported.push((table(name), export(&store, table(name)).await));
        }

        discard(&store).await;
        for (table, rows) in exported {
            import_rows(&store, table, &rows, table.has_hold()).await;
        }

        store.clock.advance(DAY);
        assert!(store.claim().await.is_empty());
        assert!(claim_inbound(&store, "held").await.is_empty());
        let visible = store.inbound.search(&InboundMessageQuery::of_tenant(TENANT_A)).await.expect("readable");
        assert_eq!(visible.items.len(), 3);
        assert_eq!(held_rows(&store).await, 4 + 1);
        assert_eq!(release(&store).await, 4 + 1);
        for delivery in store.claim().await {
            assert!(store.raw_of(delivery.message_id).await.is_some());
            store.record(&delivery, DeliveryOutcome::Delivered).await;
        }

        assert_eq!(store.queue_statistics().await, QueueStatistics::default());
        assert_eq!(claim_inbound(&store, "released").await.len(), 1);
    }

    async fn a_confirmed_target_starts_with_the_mail_that_moved(store) {
        store.accept_to(&["one@example.net", "two@example.net"]).await;
        let mut exported = Vec::new();
        for name in ["message_spool", "delivery_queue"] {
            exported.push((table(name), export(&store, table(name)).await));
        }

        discard(&store).await;
        for (table, rows) in exported {
            import_rows(&store, table, &rows, table.has_hold()).await;
        }

        set_state(&store, SwitchRole::Target, SwitchStage::Confirmed).await;
        let active = store.transfer.activate_confirmed_target(store.now()).await.expect("the target is activated");
        let expected = SwitchState { updated_at: store.now(), ..state(SwitchRole::Target, SwitchStage::Active) };
        assert_eq!(active, Some(expected));
        assert_eq!(store.transfer.state().await.expect("the state is readable"), active);
        assert_eq!(held_rows(&store).await, 0);
        assert_eq!(store.claim().await.len(), 2);
        let again = store.transfer.activate_confirmed_target(store.now()).await.expect("nothing to do");
        assert_eq!(again, None);
    }

    async fn no_other_state_is_activated(store) {
        let activate = || store.transfer.activate_confirmed_target(START);
        assert_eq!(activate().await.expect("nothing to do"), None);
        let states = [
            (SwitchRole::Source, SwitchStage::Confirmed),
            (SwitchRole::Source, SwitchStage::Fenced),
            (SwitchRole::Target, SwitchStage::Importing),
            (SwitchRole::Target, SwitchStage::Verified),
            (SwitchRole::Target, SwitchStage::Active),
        ];
        for (role, stage) in states {
            set_state(&store, role, stage).await;
            assert_eq!(activate().await.expect("nothing to do"), None);
            assert_eq!(store.transfer.state().await.expect("the state is readable"), Some(state(role, stage)));
        }
    }

    async fn a_fenced_source_only_reads(store) {
        store.accept_to(&["a@example.org"]).await;
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let webhook = inbound(&store, &domain, InboundActionKind::Webhook, store.now());
        store.inbound.accept(vec![webhook]).await.expect("the mail is accepted");
        assert!(!store.transfer.gate().is_closed());
        set_state(&store, SwitchRole::Source, SwitchStage::Fenced).await;
        let gate = store.transfer.gate();
        assert_eq!((gate.is_closed(), gate.switch_id()), (true, Some(SWITCH)));
        assert!(gate.reason().expect("a closed gate says why").contains(&SWITCH.to_string()));

        let refused = store.queue.accept(store.message()).await.expect_err("the store is fenced");
        assert_eq!(refused.kind(), StorageErrorKind::Fenced);
        let draft = inbound(&store, &domain, InboundActionKind::Store, store.now());
        let refused = store.inbound.accept(vec![draft]).await.expect_err("the store is fenced");
        assert_eq!(refused.kind(), StorageErrorKind::Fenced);
        assert!(store.claim().await.is_empty());
        assert_eq!(claim_expired(&store).await, 0);
        assert!(store.claim_webhooks().await.is_empty());
        assert!(claim_inbound(&store, "fenced").await.is_empty());
        assert!(store.maintain().await.is_empty());
        assert_eq!(read_all(&store, table("delivery_queue"), None).await.len(), 1);

        set_state(&store, SwitchRole::Source, SwitchStage::Active).await;
        assert!(!store.transfer.gate().is_closed());
        store.accept_to(&["b@example.org"]).await;
        assert_eq!(store.claim().await.len(), 2);
    }

    async fn only_some_stages_of_a_switch_close_the_store(store) {
        let (source, target) = (SwitchRole::Source, SwitchRole::Target);
        for (role, stage, is_closed) in [
            (source, SwitchStage::Quiescing, false),
            (source, SwitchStage::Draining, false),
            (source, SwitchStage::Fenced, true),
            (source, SwitchStage::Finalized, true),
            (source, SwitchStage::Active, false),
            (target, SwitchStage::Importing, true),
            (target, SwitchStage::Verified, true),
            (target, SwitchStage::Confirmed, true),
            (target, SwitchStage::Active, false),
        ] {
            set_state(&store, role, stage).await;
            assert_eq!(store.transfer.gate().is_closed(), is_closed, "{role:?} {stage:?}");
            let accepted = store.queue.accept(store.message()).await;
            assert_eq!(accepted.is_err(), is_closed, "{role:?} {stage:?}");
            assert_eq!(store.claim().await.is_empty(), is_closed, "{role:?} {stage:?}");
        }
    }

    async fn a_stage_only_advances_from_the_one_it_was_seen_in(store) {
        let fenced = state(SwitchRole::Source, SwitchStage::Fenced);
        let advance = async |to: &SwitchState, from| {
            store.transfer.advance_state(to, from).await.expect("the state can be written")
        };
        assert!(!advance(&fenced, SwitchStage::Draining).await);
        set_state(&store, SwitchRole::Source, SwitchStage::Active).await;
        assert!(!advance(&fenced, SwitchStage::Draining).await);
        assert!(!store.transfer.gate().is_closed());

        set_state(&store, SwitchRole::Source, SwitchStage::Draining).await;
        let of_another_switch = SwitchState { switch_id: Uuid::from_u128(77), ..fenced.clone() };
        assert!(!advance(&of_another_switch, SwitchStage::Draining).await);
        assert!(advance(&fenced, SwitchStage::Draining).await);
        assert!(store.transfer.gate().is_closed());
        assert_eq!(store.transfer.state().await.expect("the state is readable"), Some(fenced));
    }

    async fn a_closed_store_is_still_closed_after_a_restart(store) {
        if store.kind == Kind::SqliteInMemory {
            return;
        }

        set_state(&store, SwitchRole::Target, SwitchStage::Importing).await;
        let store = store.reopen().await;
        assert!(store.transfer.gate().is_closed());
        let expected = state(SwitchRole::Target, SwitchStage::Importing);
        assert_eq!(store.transfer.state().await.expect("readable"), Some(expected.clone()));
        assert_eq!(store.config.switch_state().await.expect("readable"), Some(expected));
        store.transfer.clear_state().await.expect("the state is cleared");
        assert_eq!(store.transfer.state().await.expect("readable"), None);
        assert!(!store.transfer.gate().is_closed());
    }

    async fn an_empty_store_has_nothing_to_move(store) {
        assert!(non_empty_tables(&store).await.is_empty());
        fill(&store).await;
        let names: Vec<&str> = tables_of(&store).iter().map(|table| table.name()).collect();
        assert_eq!(sorted(non_empty_tables(&store).await), sorted(names));
        import_rows(&store, table("api_idempotency_key"), &[], false).await;
        discard(&store).await;
        assert!(non_empty_tables(&store).await.is_empty());
        assert!(store.transfer.applied_chunks(SWITCH, Part::Queue).await.expect("readable").is_empty());
        assert_eq!(store.queue_statistics().await, QueueStatistics::default());
    }

    async fn history_is_read_by_day_when_the_store_records_it(store) {
        let index = table("message_index");
        if store.options.history.mode == HistoryMode::StatsOnly {
            assert!(!store.transfer.has_part(Part::History));
            assert!(store.transfer.history_days().await.expect("readable").is_empty());
            let refused = store.transfer.read_page(index, None, None).await.expect_err("there is no history");
            assert_eq!(refused.kind(), StorageErrorKind::InvalidInput);
            return;
        }

        store.accept(store.message_at(START - 2 * DAY, &["x@example.org"])).await;
        store.accept_to(&["y@example.org", "z@example.org"]).await;
        let today = instants::day_number(START);
        assert_eq!(store.transfer.history_days().await.expect("readable"), [today - 2, today]);
        for (name, day, expected) in [
            ("message_index", Some(today - 2), 1),
            ("message_index", Some(today - 1), 0),
            ("message_index", Some(today), 1),
            ("message_index", None, 2),
            ("message_recipient", Some(today), 2),
            ("message_recipient", None, 3),
        ] {
            assert_eq!(read_all(&store, table(name), day).await.len(), expected, "{name} {day:?}");
            let counted = store.transfer.count(table(name), day).await.expect("the rows are counted");
            assert_eq!(counted, expected as i64, "{name} {day:?}");
        }
    }

    async fn secrets_are_read_as_stored_and_can_be_replaced(store) {
        fill(&store).await;
        for (name, purpose, secret) in [
            ("dkim_key", SecretPurpose::DkimKey, vec![9, 9, 9]),
            ("object_encryption_key", SecretPurpose::ObjectEncryptionKey, vec![9, 1]),
            ("verp_key", SecretPurpose::VerpKey, vec![1, 1]),
            ("webhook_endpoint", SecretPurpose::WebhookSecret, vec![1, 2, 3]),
            ("relay_route", SecretPurpose::RelayPassword, vec![9, 9]),
            ("certificate", SecretPurpose::TlsPrivateKey, vec![4, 2]),
            ("acme_account", SecretPurpose::AcmeAccountKey, vec![1, 1]),
            ("mail_import", SecretPurpose::ImportConnection, vec![7, 7]),
            ("gateway_connection", SecretPurpose::GatewaySecret, vec![8, 3]),
        ] {
            let table = table(name);
            assert_eq!(table.secret_purpose(), Some(purpose), "{name}");
            let mut row = only(read_all(&store, table, None).await);
            assert_eq!(table.secret(&row), Some(secret.as_slice()), "{name}");
            let before = table.canonical(&row).expect("the row is written");
            table.set_secret(&mut row, vec![5; 4]);
            assert_eq!(table.secret(&row), Some([5; 4].as_slice()), "{name}");
            assert_eq!(table.canonical(&row).expect("the row is written"), before, "{name}");
        }

        let plain = table("tenant");
        assert_eq!(plain.secret_purpose(), None);
    }

    async fn an_acme_challenge_is_not_moved(store) {
        fill(&store).await;
        let table = table("acme_renewal");
        let row = only(read_all(&store, table, None).await);
        let json = table.to_json(&row).expect("the row is written");
        assert!(!json.contains("challenge") && json.contains("advice_json"), "{json}");
    }
}
