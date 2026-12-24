use std::collections::BTreeSet;

use eggmail_core::ids;
use eggmail_storage::StorageErrorKind;
use eggmail_storage::records::{
    AcceptedMessage, AttachmentInfo, DashboardRole, DeliveryAttempt, DeliveryOutcome, Domain, DomainStatus,
    InboundMessageQuery, IntakeResult, MessageContent, MessageEventType, MessageQuery, Setting, SmtpCredential,
    StatPeriod, Suppression, SuppressionReason, TlsInfo,
};
use uuid::Uuid;

use crate::configuration::{domain, tenant};
use crate::harness::{DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, address, content, key, only};
use crate::users::add_user;

const PAYLOADS: [&str; 32] = [
    "' OR '1'='1",
    "' OR 1=1 --",
    "'; DROP TABLE messages; --",
    "\"; DROP TABLE tenants; --",
    "') OR ('1'='1",
    "' UNION SELECT NULL,NULL,NULL --",
    "\\' OR 1=1 --",
    "1; SELECT pg_sleep(30); --",
    "'||(SELECT 1)||'",
    "%",
    "%%",
    "_",
    "\\",
    "\\%",
    "[a-z]",
    "'",
    "\"",
    "`",
    "--",
    "/*",
    "*/",
    "{{7*7}}",
    "$1",
    "@p0",
    ":name",
    "?",
    "\0",
    "a\0b",
    "\r\n",
    "Robert'); DROP TABLE Students;--",
    "ＵＮＩＯＮ ＳＥＬＥＣＴ",
    "\u{202e}\u{202e}",
];

struct Seeded {
    of_a: Vec<Uuid>,
    of_b: Vec<Uuid>,
    hostile: Uuid,
}

fn payloads() -> Vec<String> {
    let long = format!("x'{}", "x".repeat(5000));
    PAYLOADS.iter().map(|payload| (*payload).to_owned()).chain([long]).collect()
}

fn storable_payloads(max_length: usize) -> impl Iterator<Item = String> {
    payloads().into_iter().filter(move |payload| !payload.contains('\0') && payload.len() < max_length)
}

async fn seed(store: &TestStore) -> Seeded {
    let mut of_a = Vec::new();
    let mut of_b = Vec::new();
    for number in 0..3 {
        let received_at = START + MINUTE * number;
        let to_a = store.message_at(received_at, &[format!("alice{number}@example.org").as_str()]);
        let to_b = store.message_at(received_at, &[format!("bob{number}@example.net").as_str()]);
        let for_a = AcceptedMessage {
            envelope_from: address(&format!("sender{number}@a.example")),
            content: Some(content(&format!("A subject {number}"))),
            tags: vec!["a-tag".to_owned()],
            ..to_a
        };
        let for_b = AcceptedMessage {
            tenant_id: TENANT_B,
            envelope_from: address(&format!("sender{number}@b.example")),
            content: Some(content(&format!("B secret {number}"))),
            tags: vec!["b-tag".to_owned()],
            ..to_b
        };
        of_a.push(store.accept(for_a).await.message_id);
        of_b.push(store.accept(for_b).await.message_id);
    }

    let hostile = AcceptedMessage {
        envelope_from: address("x@a.example"),
        content: Some(content("' OR '1'='1")),
        tags: vec!["it's".to_owned()],
        ..store.message_at(START + 5 * MINUTE, &["o'brien@example.org"])
    };
    let hostile = store.accept(hostile).await.message_id;
    of_a.push(hostile);
    Seeded { of_a, of_b, hostile }
}

async fn search(store: &TestStore, query: &MessageQuery) -> Vec<Uuid> {
    let page = store.history.search(query).await.expect("the search is answered");
    page.items.into_iter().map(|summary| summary.message_id).collect()
}

fn filters(tenant_id: Uuid, text: &str) -> [MessageQuery; 5] {
    let query = MessageQuery { tenant_id: Some(tenant_id), ..MessageQuery::default() };
    let text = Some(text.to_owned());
    [
        MessageQuery { recipient: text.clone(), ..query.clone() },
        MessageQuery { sender: text.clone(), ..query.clone() },
        MessageQuery { subject_contains: text.clone(), ..query.clone() },
        MessageQuery { status: text.clone(), ..query.clone() },
        MessageQuery { tag: text, ..query },
    ]
}

fn all_of(tenant_id: Uuid) -> MessageQuery {
    MessageQuery { tenant_id: Some(tenant_id), limit: 200, ..MessageQuery::default() }
}

async fn add_tenants(store: &TestStore) {
    for (id, name) in [(TENANT_A, "Acme"), (TENANT_B, "Globex")] {
        store.config.upsert_tenant(&tenant(id, name)).await.expect("the tenant is saved");
    }
}

fn suppression(address: &str, source: &str) -> Suppression {
    Suppression {
        tenant_id: TENANT_A,
        address: address.to_owned(),
        reason: SuppressionReason::Manual,
        source: Some(source.to_owned()),
        created_at: START,
        message_id: None,
    }
}

on_full_stores! {
    async fn a_filter_never_widens_a_search_beyond_its_tenant(store) {
        let seeded = seed(&store).await;
        store.clock.advance(HOUR);
        for payload in payloads() {
            for query in filters(TENANT_A, &payload) {
                let found = search(&store, &query).await;
                assert!(found.iter().all(|id| seeded.of_a.contains(id)), "{query:?} found {found:?}");
            }

            for query in filters(TENANT_B, &payload) {
                let found = search(&store, &query).await;
                assert!(found.iter().all(|id| seeded.of_b.contains(id)), "{query:?} found {found:?}");
            }
        }

        assert_eq!(search(&store, &all_of(TENANT_A)).await.len(), seeded.of_a.len());
        assert_eq!(search(&store, &all_of(TENANT_B)).await.len(), seeded.of_b.len());
    }

    async fn a_hostile_value_is_found_literally_and_nothing_else_is(store) {
        let seeded = seed(&store).await;
        let [recipient, _, subject, _, _] = filters(TENANT_A, "' OR '1'='1");
        assert_eq!(search(&store, &subject).await, [seeded.hostile]);
        assert!(search(&store, &recipient).await.is_empty());
        let [recipient, ..] = filters(TENANT_A, "o'brien@example.org");
        assert_eq!(search(&store, &recipient).await, [seeded.hostile]);
        let [.., tag] = filters(TENANT_A, "it's");
        assert_eq!(search(&store, &tag).await, [seeded.hostile]);

        for text in ["' OR '2'='2", "o'brien@example.org' OR '1'='1", "%", "_", "\\", "%@example.org"] {
            for query in filters(TENANT_A, text) {
                assert!(search(&store, &query).await.is_empty(), "{query:?}");
            }
        }
    }

    async fn a_history_cursor_is_never_executed_and_never_shows_another_tenant(store) {
        let seeded = seed(&store).await;
        store.clock.advance(HOUR);
        let one_of_b = MessageQuery { limit: 1, ..all_of(TENANT_B) };
        let first = store.history.search(&one_of_b).await.expect("the search is answered");
        let cursor_of_b = first.next_cursor.expect("tenant B has more messages");
        for cursor in payloads().into_iter().chain([cursor_of_b]) {
            let query = MessageQuery { cursor: Some(cursor), ..all_of(TENANT_A) };
            match store.history.search(&query).await {
                Ok(page) => {
                    assert!(page.items.iter().all(|item| !seeded.of_b.contains(&item.message_id)), "{query:?}");
                }
                Err(error) => assert_eq!(error.kind(), StorageErrorKind::InvalidInput, "{query:?}"),
            }
        }
    }

    async fn text_with_a_null_character_is_accepted_and_kept_as_a_replacement_character(store) {
        let message = AcceptedMessage {
            message_id_header: Some("<a\0b@example.com>".to_owned()),
            tags: vec!["t\0ag".to_owned()],
            content: Some(MessageContent {
                subject: Some("sub\0ject".to_owned()),
                text: Some("te\0xt".to_owned()),
                html: Some("<p>h\0tml</p>".to_owned()),
                attachments: vec![AttachmentInfo {
                    file_name: Some("a\0.pdf".to_owned()),
                    content_type: Some("application/pdf".to_owned()),
                    size: 1,
                    content_id: Some("c\0id".to_owned()),
                }],
                truncated: false,
            }),
            ..store.message()
        };
        let message = store.accept(message).await;
        let detail = store.detail(message.message_id).await.expect("the message is recorded");
        assert_eq!(detail.summary.subject.as_deref(), Some("sub\u{fffd}ject"));
        assert_eq!(detail.summary.tags, ["t\u{fffd}ag"]);
    }

    async fn a_search_for_text_that_cannot_be_stored_matches_nothing(store) {
        let message = AcceptedMessage {
            content: Some(content("a\u{fffd}b")),
            tags: vec!["t\u{fffd}".to_owned()],
            ..store.message_to(&["a-b@example.org"])
        };
        let message = store.accept(message).await;
        let [_, _, subject, _, _] = filters(TENANT_A, "a\u{fffd}b");
        assert_eq!(search(&store, &subject).await, [message.message_id]);
        for text in ["a\0b", "t\0", "a\0b@example.org", "sender@example.com\0"] {
            for query in filters(TENANT_A, text) {
                assert!(search(&store, &query).await.is_empty(), "{query:?}");
            }
        }
    }
}

on_every_store! {
    async fn received_mail_is_searched_and_erased_by_literal_filters(store) {
        for payload in payloads() {
            let query = InboundMessageQuery::of_tenant(TENANT_A);
            let text = Some(payload.clone());
            for query in [
                InboundMessageQuery { recipient: text.clone(), ..query.clone() },
                InboundMessageQuery { sender: text.clone(), ..query.clone() },
                InboundMessageQuery { subject_contains: text.clone(), ..query.clone() },
            ] {
                let page = store.inbound.search(&query).await.expect("the search is answered");
                assert!(page.items.is_empty(), "{query:?}");
                match store.inbound.delete_matching(&query).await {
                    Ok(deleted) => assert_eq!(deleted, 0, "{query:?}"),
                    Err(error) => {
                        assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
                        assert!(payload.trim().is_empty(), "only a blank filter is refused: {query:?}");
                    }
                }
            }
        }
    }

    async fn lookups_take_their_input_literally(store) {
        let config = &store.config;
        add_tenants(&store).await;
        let credential = SmtpCredential {
            id: ids::new_id(),
            tenant_id: TENANT_A,
            user_name: "app-mailer".to_owned(),
            password_hash: "hash".to_owned(),
            enabled: true,
            created_at: START,
        };
        config.upsert_smtp_credential(&credential).await.expect("the credential is saved");
        add_user(&store, "alice", DashboardRole::Tenant).await;
        let verified = Domain { status: DomainStatus::Verified, ..domain("example.com", TENANT_A) };
        config.upsert_domain(&verified).await.expect("the domain is saved");
        config.add_suppression(&suppression("blocked@example.org", "test")).await.expect("the suppression is saved");

        for payload in payloads() {
            let text = payload.as_str();
            assert!(config.find_smtp_credential(text).await.expect("readable").is_none(), "{text}");
            assert!(config.find_dashboard_user(text).await.expect("readable").is_none(), "{text}");
            assert!(config.tenant_by_slug(text).await.expect("readable").is_none(), "{text}");
            assert!(config.find_domain(text).await.expect("readable").is_none(), "{text}");
            assert!(config.mailbox_by_address(text).await.expect("readable").is_none(), "{text}");
            assert!(config.acme_account(text).await.expect("readable").is_none(), "{text}");
            assert!(config.find_api_key(text.as_bytes()).await.expect("readable").is_none(), "{text}");
            assert!(!config.is_suppressed(TENANT_A, text).await.expect("readable"), "{text}");
            assert!(!config.remove_suppression(TENANT_A, text).await.expect("answered"), "{text}");
        }

        assert!(config.find_smtp_credential("app-mailer").await.expect("readable").is_some());
        assert!(config.find_dashboard_user("alice").await.expect("readable").is_some());
        assert!(config.tenant_by_slug("acme").await.expect("readable").is_some());
        assert!(config.find_domain("example.com").await.expect("readable").is_some());
        assert!(config.is_suppressed(TENANT_A, "blocked@example.org").await.expect("readable"));
        assert_eq!(config.tenants().await.expect("readable").len(), 2);
    }

    async fn hostile_text_is_stored_unchanged_and_never_executed(store) {
        let config = &store.config;
        add_tenants(&store).await;
        for (number, payload) in storable_payloads(1000).enumerate() {
            let address = format!("{}@example.org", payload.replace(['\r', '\n'], " "));
            config.add_suppression(&suppression(&address, &payload)).await.expect("the suppression is saved");
            assert!(config.is_suppressed(TENANT_A, &address).await.expect("readable"), "{address}");
            assert!(!config.is_suppressed(TENANT_B, &address).await.expect("readable"), "{address}");
            let setting = Setting {
                key: format!("test.{number}"),
                tenant_id: Some(TENANT_A),
                value_json: format!("{payload:?}"),
                updated_at: START,
            };
            config.set_setting(&setting).await.expect("the setting is saved");
            let settings = config.settings(Some(TENANT_A)).await.expect("readable");
            let stored = settings.iter().find(|stored| stored.key == setting.key).expect("the setting is stored");
            assert_eq!(stored.value_json, setting.value_json);
        }

        let suppressed = config.suppressions(TENANT_A, None, 500).await.expect("readable").items;
        let distinct: BTreeSet<&str> = suppressed.iter().map(|suppression| suppression.address.as_str()).collect();
        assert_eq!(distinct.len(), suppressed.len());
        for cursor in payloads() {
            match config.suppressions(TENANT_B, Some(&cursor), 50).await {
                Ok(page) => assert!(page.items.is_empty(), "{cursor}"),
                Err(error) => assert_eq!(error.kind(), StorageErrorKind::InvalidInput, "{cursor}"),
            }
        }

        assert_eq!(config.tenants().await.expect("readable").len(), 2);
    }

    async fn a_hostile_idempotency_key_is_a_literal_of_its_tenant(store) {
        for payload in storable_payloads(255) {
            let with_key = || AcceptedMessage { idempotency: key(&payload), ..store.message() };
            let first = store.accept(with_key()).await;
            let repeated = store.queue.accept(with_key()).await.expect("the repeat is answered");
            assert!(!repeated.is_accepted(), "{payload}");
            assert_eq!(repeated.message_id(), first.message_id, "{payload}");
            store.accept(AcceptedMessage { tenant_id: TENANT_B, ..with_key() }).await;
        }
    }

    async fn an_attempt_is_recorded_whatever_the_remote_server_answered(store) {
        let long = "é".repeat(3000);
        let answers =
            ["250 ok\0 rest", "'); DROP TABLE messages; --", "\u{1}\u{1f}\u{7f}", "x\u{fffd}y", long.as_str()];
        for (number, hostile) in answers.into_iter().enumerate() {
            let message = store.accept_to(&[format!("u{number}@example.org").as_str()]).await;
            let claimed = store.claim().await;
            let delivery = only(claimed.into_iter().filter(|claim| claim.message_id == message.message_id).collect());
            let next_attempt_at = store.now() + DAY;
            let attempt = DeliveryAttempt {
                smtp_code: Some(451),
                enhanced_code: Some("4.7.1".to_owned()),
                message: Some(hostile.to_owned()),
                mx_host: Some(format!("mx.{hostile}")),
                route: Some(format!("direct {hostile}")),
                tls: Some(TlsInfo {
                    used: true,
                    peer_subject: Some(format!("CN={hostile}")),
                    peer_issuer: Some(format!("CN=Issuer {hostile}")),
                    policy_errors: Some(hostile.to_owned()),
                    ..TlsInfo::default()
                }),
                ..store.attempt(&delivery, DeliveryOutcome::Deferred { next_attempt_at })
            };
            store.record_attempt(attempt).await;
            if store.is_full() {
                let types = store.event_types(message.message_id).await;
                assert!(types.contains(&MessageEventType::Deferred), "{hostile}: {types:?}");
            }

            store.clock.advance(10 * MINUTE);
        }

        assert_eq!(store.queue_statistics().await.deferred, 5);
    }

    async fn statistics_and_recent_events_stay_inside_their_tenant(store) {
        seed(&store).await;
        store.flush().await;
        for tenant_id in [TENANT_A, TENANT_B] {
            let rows = store
                .statistics
                .query(Some(tenant_id), START - DAY, START + DAY, StatPeriod::Hour)
                .await
                .expect("the statistics are readable");
            assert!(!rows.is_empty());
            assert!(rows.iter().all(|row| row.tenant_id == tenant_id));
            let events = store.recent_events(Some(tenant_id), 100).await;
            assert!(events.iter().all(|event| event.tenant_id == tenant_id));
        }
    }

    async fn a_repeated_key_is_answered_with_the_stored_message_only(store) {
        let first = store.accept(AcceptedMessage { idempotency: key("' OR '1'='1"), ..store.message() }).await;
        let other = AcceptedMessage { idempotency: key("' OR '2'='2"), ..store.message() };
        let answer = store.queue.accept(other.clone()).await.expect("the message is accepted");
        assert_eq!(answer, IntakeResult::Accepted(other.message_id));
        assert_ne!(answer.message_id(), first.message_id);
    }
}
