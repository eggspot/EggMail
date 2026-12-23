use eggmail_core::ids;
use eggmail_storage::records::{
    AcceptedMessage, AttemptWindow, DeliveryOutcome, LateReport, MessageContent, MessageEventType, MessageQuery, Page,
    RecordedContent, StatCounter,
};
use eggmail_storage::{StorageErrorKind, options};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::harness::{
    Claim, DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, address, content, count, only, recorded,
};

const SECOND: std::time::Duration = std::time::Duration::from_secs(1);
const MILLISECOND: std::time::Duration = std::time::Duration::from_millis(1);
const ALICE: &str = "alice@example.org";
const BOB: &str = "bob@example.org";

async fn search(store: &TestStore, query: MessageQuery) -> Vec<Uuid> {
    let page = store.history.search(&query).await.expect("the history is readable");
    page.items.into_iter().map(|summary| summary.message_id).collect()
}

async fn with_short_retention(store: TestStore) -> TestStore {
    store
        .reopen_with(|options| {
            options.content.retention_days = 6;
            options.retention.metadata_days = 20;
        })
        .await
}

async fn with_content(store: TestStore, change: impl FnOnce(&mut options::ContentOptions)) -> TestStore {
    store.reopen_with(|options| change(&mut options.content)).await
}

fn about(store: &TestStore, header: &str, recipients: &[&str]) -> AcceptedMessage {
    AcceptedMessage { message_id_header: Some(header.to_owned()), ..store.message_to(recipients) }
}

fn bounce(at: OffsetDateTime, recipient: &str) -> LateReport {
    LateReport {
        event_type: MessageEventType::Bounced,
        at,
        recipient: Some(recipient.to_owned()),
        smtp_code: Some(550),
        enhanced_code: Some("5.1.1".to_owned()),
        message: Some("mailbox unavailable".to_owned()),
        attempted_within: None,
        sending_domain_id_prefix: None,
    }
}

fn bounce_within(at: OffsetDateTime, recipient: &str, from: OffsetDateTime, until: OffsetDateTime) -> LateReport {
    LateReport { attempted_within: Some(AttemptWindow { from, until }), ..bounce(at, recipient) }
}

async fn attach(store: &TestStore, header: &str, report: LateReport) -> Option<Uuid> {
    store.history.attach_report(TENANT_A, header, &report).await.expect("the report is answered")
}

async fn deliver_all(store: &TestStore) {
    for delivery in store.claim().await {
        store.record(&delivery, DeliveryOutcome::Delivered).await;
    }
}

on_full_stores! {
    async fn search_pages_newest_first_without_gaps(store) {
        let mut accepted = Vec::new();
        for number in 0..25_u32 {
            let received_at = START - 30 * HOUR + number * 150 * MINUTE;
            accepted.push(store.accept(store.message_at(received_at, &[ALICE])).await.message_id);
        }

        accepted.reverse();
        let mut seen = Vec::new();
        let mut cursor = None;
        for has_more in [true, true, false] {
            let query = MessageQuery { limit: 10, cursor, ..MessageQuery::default() };
            let page = store.history.search(&query).await.expect("the history is readable");
            seen.extend(page.items.iter().map(|summary| summary.message_id));
            assert_eq!(page.next_cursor.is_some(), has_more);
            cursor = page.next_cursor;
        }

        assert_eq!(seen, accepted);
    }

    async fn a_page_that_ends_with_the_last_message_has_no_cursor(store) {
        for _ in 0..3 {
            store.accept(store.message()).await;
        }

        for (limit, items, has_more) in [(1, 1, true), (3, 3, false)] {
            let query = MessageQuery { limit, ..MessageQuery::default() };
            let page = store.history.search(&query).await.expect("the history is readable");
            assert_eq!((page.items.len(), page.next_cursor.is_some()), (items, has_more));
        }
    }

    async fn an_invalid_cursor_is_refused(store) {
        let query = MessageQuery { cursor: Some("!!not-a-cursor!!".to_owned()), ..MessageQuery::default() };
        let error = store.history.search(&query).await.expect_err("the cursor is invalid");
        assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
    }

    async fn recipients_are_listed_sorted_and_only_for_the_tenant(store) {
        let mine = store.accept_to(&["zed@example.org", "amy@example.org", BOB]).await.message_id;
        let theirs = AcceptedMessage { tenant_id: TENANT_B, ..store.message() };
        let theirs = store.accept(theirs).await.message_id;
        for (max, expected) in [(10, vec!["amy@example.org", BOB, "zed@example.org"]), (2, vec!["amy@example.org", BOB])] {
            let requested = [mine, theirs, ids::new_id()];
            let found = store.history.recipients(TENANT_A, &requested, max).await.expect("the history is readable");
            assert_eq!(found.len(), 1);
            assert_eq!(found[&mine], expected);
        }

        assert!(store.history.recipients(TENANT_A, &[], 5).await.expect("nothing is read").is_empty());
    }

    async fn search_filters_by_every_field(store) {
        let accept = async |tenant_id, recipients: &[&str], from, subject, minutes: u32| {
            let message = AcceptedMessage {
                tenant_id,
                envelope_from: address(from),
                content: Some(content(subject)),
                ..store.message_at(START + minutes * MINUTE, recipients)
            };
            store.accept(message).await.message_id
        };
        let news = "news@sender.example";
        let digest = accept(TENANT_A, &["Alice@example.org", "bob@example.net"], news, "Weekly Digest", 0).await;
        let invoice = accept(TENANT_A, &["carol@example.org"], "billing@sender.example", "Invoice 42", 10).await;
        let welcome = accept(TENANT_B, &[ALICE], news, "Welcome", 20).await;
        store.clock.advance(30 * MINUTE);
        let all = MessageQuery::default;
        let text = |text: &str| Some(text.to_owned());
        let cases: [(MessageQuery, Vec<Uuid>); 17] = [
            (all(), vec![welcome, invoice, digest]),
            (MessageQuery { tenant_id: Some(TENANT_A), ..all() }, vec![invoice, digest]),
            (MessageQuery { tenant_id: Some(TENANT_B), ..all() }, vec![welcome]),
            (MessageQuery { recipient: text("ALICE@example.org"), ..all() }, vec![welcome, digest]),
            (MessageQuery { tenant_id: Some(TENANT_A), recipient: text(ALICE), ..all() }, vec![digest]),
            (MessageQuery { recipient: text("bob@example.net"), ..all() }, vec![digest]),
            (MessageQuery { recipient: text("nobody@example.net"), ..all() }, vec![]),
            (MessageQuery { sender: text(news), ..all() }, vec![welcome, digest]),
            (MessageQuery { sender: text("BILLING@sender.example"), ..all() }, vec![invoice]),
            (MessageQuery { subject_contains: text("invoice"), ..all() }, vec![invoice]),
            (MessageQuery { subject_contains: text("ekly Dig"), ..all() }, vec![digest]),
            (MessageQuery { subject_contains: text("zzz"), ..all() }, vec![]),
            (MessageQuery { status: text("queued"), ..all() }, vec![welcome, invoice, digest]),
            (MessageQuery { status: text("delivered"), ..all() }, vec![]),
            (
                MessageQuery { from: Some(START + 5 * MINUTE), to: Some(START + 15 * MINUTE), ..all() },
                vec![invoice],
            ),
            (MessageQuery { from: Some(START + 10 * MINUTE), ..all() }, vec![welcome, invoice]),
            (MessageQuery { to: Some(START + 20 * MINUTE), ..all() }, vec![invoice, digest]),
        ];
        for (query, expected) in cases {
            assert_eq!(search(&store, query.clone()).await, expected, "{query:?}");
        }
    }

    async fn wildcards_in_a_subject_search_are_plain_text(store) {
        let mut accepted = Vec::new();
        for subject in ["100% sure_thing", "100 sureXthing"] {
            let message = AcceptedMessage { content: Some(content(subject)), ..store.message() };
            accepted.push(store.accept(message).await.message_id);
        }

        for (text, expected) in [
            ("100% sure", &accepted[..1]),
            ("sure_thing", &accepted[..1]),
            ("e_t", &accepted[..1]),
            ("100\\", &[]),
        ] {
            let query = MessageQuery { subject_contains: Some(text.to_owned()), ..MessageQuery::default() };
            assert_eq!(search(&store, query).await, expected, "{text}");
        }
    }

    async fn a_status_search_follows_the_outcome(store) {
        store.accept_to(&["good@example.org"]).await;
        store.accept_to(&["bad@example.org"]).await;
        let mut expected = Vec::new();
        for delivery in store.claim().await {
            let is_good = delivery.recipient.local_part() == "good";
            store.record(&delivery, if is_good { DeliveryOutcome::Delivered } else { DeliveryOutcome::Failed }).await;
            expected.push((if is_good { "delivered" } else { "Bounced" }, delivery.message_id));
        }

        for (status, message_id) in expected {
            let query = MessageQuery { status: Some(status.to_owned()), ..MessageQuery::default() };
            assert_eq!(search(&store, query).await, [message_id], "{status}");
        }
    }

    async fn a_message_is_visible_only_to_its_tenant(store) {
        let id = store.accept(store.message()).await.message_id;
        assert!(store.detail(id).await.is_some());
        assert_eq!(store.history.message(TENANT_B, id).await.expect("the history is readable"), None);
        assert!(store.history.events(TENANT_B, id).await.expect("the history is readable").is_empty());
        assert_eq!(store.detail(ids::new_id()).await, None);
    }

    async fn a_summary_describes_the_message(store) {
        let message = AcceptedMessage {
            envelope_from: address("Boss@example.com"),
            content: Some(content("Plan")),
            raw: store.raw(4321),
            ..store.message_to(&["a@example.org", "b@example.org"])
        };
        let id = store.accept(message).await.message_id;
        let summary = store.detail(id).await.expect("the message is recorded").summary;
        assert_eq!(summary.envelope_from, "Boss@example.com");
        assert_eq!(summary.subject.as_deref(), Some("Plan"));
        assert_eq!((summary.recipient_count, summary.size), (2, 4321));
        assert_eq!((summary.received_at, summary.tenant_id), (START, TENANT_A));
    }

    async fn tags_are_stored_and_found_exactly(store) {
        let accept = async |tags: &[&str]| {
            let tags = tags.iter().map(|tag| (*tag).to_owned()).collect();
            store.accept(AcceptedMessage { tags, ..store.message() }).await.message_id
        };
        let first = accept(&["welcome", "vip", "über"]).await;
        let second = accept(&["welcome-back", "bar\"vip"]).await;
        let plain = accept(&[]).await;
        for (id, tags) in [(first, vec!["welcome", "vip", "über"]), (second, vec!["welcome-back", "bar\"vip"]), (plain, vec![])] {
            assert_eq!(store.detail(id).await.expect("the message is recorded").summary.tags, tags);
        }

        for (tenant_id, tag, expected) in [
            (None, "welcome", vec![first]),
            (None, "welcome-back", vec![second]),
            (None, "vip", vec![first]),
            (None, "bar\"vip", vec![second]),
            (None, "über", vec![first]),
            (None, "wel", vec![]),
            (None, "WELCOME", vec![]),
            (Some(TENANT_B), "welcome", vec![]),
        ] {
            let query = MessageQuery { tenant_id, tag: Some(tag.to_owned()), ..MessageQuery::default() };
            assert_eq!(search(&store, query).await, expected, "{tag}");
        }
    }

    async fn a_late_bounce_is_attached_by_the_message_id_header(store) {
        let id = store.accept(about(&store, "<Abc.123@mail.Example.com>", &[ALICE])).await.message_id;
        deliver_all(&store).await;
        store.clock.advance(5 * MINUTE);
        let report = bounce(store.now(), ALICE);
        assert_eq!(attach(&store, " abc.123@MAIL.example.com ", report).await, Some(id));
        let events = store.events(id).await;
        let types: Vec<MessageEventType> = events.iter().map(|event| event.event_type).collect();
        assert_eq!(types, [MessageEventType::Queued, MessageEventType::Delivered, MessageEventType::Bounced]);
        let event = &events[2];
        assert_eq!(event.recipient.as_deref(), Some(ALICE));
        assert_eq!((event.smtp_code, event.enhanced_code.as_deref()), (Some(550), Some("5.1.1")));
        assert_eq!(event.message.as_deref(), Some("mailbox unavailable"));
        assert_eq!((event.delivery_id, event.at), (None, store.now()));
        assert_eq!(store.status(id).await.as_deref(), Some("bounced"));
    }

    async fn a_late_bounce_of_one_recipient_is_partial_and_a_complaint_wins(store) {
        let id = store.accept(about(&store, "multi@x", &["a@example.org", "b@example.org"])).await.message_id;
        deliver_all(&store).await;
        assert_eq!(store.status(id).await.as_deref(), Some("delivered"));
        attach(&store, "<multi@x>", bounce(START, "b@example.org")).await;
        assert_eq!(store.status(id).await.as_deref(), Some("partial"));
        let complaint = LateReport { event_type: MessageEventType::Complained, ..bounce(START, "a@example.org") };
        attach(&store, "<multi@x>", complaint).await;
        assert_eq!(store.status(id).await.as_deref(), Some("complained"));
        let types = store.event_types(id).await;
        for wanted in [MessageEventType::Bounced, MessageEventType::Complained] {
            assert_eq!(types.iter().filter(|event_type| **event_type == wanted).count(), 1);
        }
    }

    async fn a_late_report_needs_a_known_message_of_the_tenant(store) {
        let store = with_short_retention(store).await;
        let id = store.accept(about(&store, "<mine@x>", &[ALICE])).await.message_id;
        let of_other_tenant = store.history.attach_report(TENANT_B, "<mine@x>", &bounce(START, ALICE)).await;
        assert_eq!(of_other_tenant.expect("the report is answered"), None);
        for header in ["<unknown@x>", "  "] {
            assert_eq!(attach(&store, header, bounce(START, ALICE)).await, None, "{header}");
        }

        assert_eq!(store.event_types(id).await, [MessageEventType::Queued]);
        store.clock.advance(21 * DAY);
        assert_eq!(attach(&store, "<mine@x>", bounce(store.now(), ALICE)).await, None);
    }

    async fn a_late_report_needs_a_recipient_of_the_message(store) {
        let id = store.accept(about(&store, "<sent@x>", &[ALICE, BOB])).await.message_id;
        assert_eq!(attach(&store, "<sent@x>", bounce(START, "carol@example.org")).await, None);
        assert_eq!(store.event_types(id).await, [MessageEventType::Queued]);
        assert_eq!(attach(&store, "<sent@x>", bounce(START, " Bob@Example.ORG ")).await, Some(id));
        let without_recipient = LateReport { recipient: None, ..bounce(START, ALICE) };
        assert_eq!(attach(&store, "<sent@x>", without_recipient).await, Some(id));
        assert_eq!(store.events(id).await.len(), 3);
    }

    async fn a_reused_message_id_header_means_the_newest_message_to_the_recipient(store) {
        let at = |minutes: u32| START + minutes * MINUTE;
        let accept = async |minutes, recipients: &[&str]| {
            let message = AcceptedMessage {
                message_id_header: Some("<again@x>".to_owned()),
                ..store.message_at(at(minutes), recipients)
            };
            store.accept(message).await.message_id
        };
        let to_alice = accept(0, &[ALICE]).await;
        let to_bob = accept(1, &[BOB]).await;
        assert_eq!(attach(&store, "<again@x>", bounce(START, ALICE)).await, Some(to_alice));
        assert_eq!(attach(&store, "<again@x>", bounce(START, BOB)).await, Some(to_bob));
        let newer_to_alice = accept(2, &[ALICE]).await;
        assert_eq!(attach(&store, "<again@x>", bounce(START, ALICE)).await, Some(newer_to_alice));
    }

    async fn an_attempt_window_confirms_only_an_attempt_to_that_recipient_inside_it(store) {
        let id = store.accept(about(&store, "<window@x>", &["Alice@Example.ORG", BOB])).await.message_id;
        let claimed = store.claim().await;
        let alice = claimed.iter().find(|delivery| delivery.recipient.local_part() == "Alice").expect("a delivery");
        store.clock.advance(3 * MINUTE);
        let attempted = store.now();
        store.defer(alice, attempted + HOUR).await;
        store.clock.advance(MINUTE);
        let now = store.now();
        for (recipient, from, until) in [
            (BOB, attempted - HOUR, attempted + HOUR),
            (ALICE, attempted - HOUR, attempted),
            (ALICE, attempted + MILLISECOND, attempted + 2 * HOUR),
        ] {
            assert_eq!(attach(&store, "<window@x>", bounce_within(now, recipient, from, until)).await, None);
        }

        assert_eq!(store.event_types(id).await, [MessageEventType::Queued, MessageEventType::Deferred]);
        let inside = bounce_within(now, " alice@example.org ", attempted, attempted + MILLISECOND);
        assert_eq!(attach(&store, "<window@x>", inside).await, Some(id));
    }

    async fn an_attached_report_does_not_confirm_another_one(store) {
        let id = store.accept(about(&store, "<twice@x>", &[ALICE])).await.message_id;
        store.clock.advance(10 * MINUTE);
        let now = store.now();
        assert_eq!(attach(&store, "<twice@x>", bounce(now, ALICE)).await, Some(id));
        let second = bounce_within(now, ALICE, now - MINUTE, now + MINUTE);
        assert_eq!(attach(&store, "<twice@x>", second).await, None);
    }

    async fn an_attempt_window_picks_the_message_that_was_attempted_inside_it(store) {
        let mut attempts = Vec::new();
        for _ in 0..2 {
            let id = store.accept(about(&store, "<reused@x>", &[ALICE])).await.message_id;
            deliver_all(&store).await;
            attempts.push((id, store.now()));
            store.clock.advance(3 * HOUR);
        }

        for (id, attempted) in attempts {
            let report = bounce_within(store.now(), ALICE, attempted, attempted + HOUR);
            assert_eq!(attach(&store, "<reused@x>", report).await, Some(id));
        }
    }

    async fn a_report_bound_to_a_sending_domain_needs_a_message_of_that_domain(store) {
        let domains = [0, 1, 2].map(|number: u32| ids::new_id_at(START + number * SECOND));
        let mut sent = Vec::new();
        for sending_domain_id in [domains[0], domains[1], Uuid::nil()] {
            let sending_domain_id = Some(sending_domain_id);
            let message = AcceptedMessage { sending_domain_id, ..about(&store, "<domain@x>", &[ALICE]) };
            sent.push(store.accept(message).await.message_id);
            deliver_all(&store).await;
        }

        let bound_to = |domain_id: Uuid| LateReport {
            sending_domain_id_prefix: Some(ids::prefix64(domain_id)),
            ..bounce_within(START, ALICE, START, START + HOUR)
        };
        for (domain_id, expected) in
            [(domains[2], None), (domains[0], Some(sent[0])), (domains[1], Some(sent[1])), (Uuid::nil(), Some(sent[2]))]
        {
            assert_eq!(attach(&store, "<domain@x>", bound_to(domain_id)).await, expected);
        }
    }

    async fn content_expires_before_the_metadata(store) {
        let store = with_short_retention(store).await;
        let id = store.accept(AcceptedMessage { retain_raw: true, ..store.message() }).await.message_id;
        deliver_all(&store).await;
        store.clock.advance(5 * DAY);
        let detail = store.detail(id).await.expect("the message is recorded");
        assert_eq!(recorded(&detail), &content("Hello world"));
        assert!(store.retained(TENANT_A, id).await.is_some());
        store.clock.advance(36 * HOUR);
        for _ in 0..2 {
            let detail = store.detail(id).await.expect("the metadata is kept");
            assert_eq!(detail.content, RecordedContent::Expired);
            assert_eq!(detail.summary.status, "delivered");
            assert_eq!(store.retained(TENANT_A, id).await, None);
            assert_eq!(store.events(id).await.len(), 2);
            assert_eq!(search(&store, MessageQuery::default()).await, [id]);
            store.maintain().await;
        }
    }

    async fn metadata_disappears_with_its_retention(store) {
        let store = with_short_retention(store).await;
        let id = store.accept(store.message()).await.message_id;
        store.clock.advance(21 * DAY);
        for _ in 0..2 {
            assert_eq!(store.detail(id).await, None);
            assert!(store.events(id).await.is_empty());
            assert!(search(&store, MessageQuery::default()).await.is_empty());
            store.maintain().await;
        }
    }

    async fn metadata_without_a_limit_is_kept(store) {
        let store = store.reopen_with(|options| options.retention.metadata_days = 0).await;
        let id = store.accept(store.message()).await.message_id;
        store.clock.advance(800 * DAY);
        store.maintain().await;
        let detail = store.detail(id).await.expect("the metadata is kept");
        assert_eq!(detail.content, RecordedContent::Expired);
        assert_eq!(search(&store, MessageQuery::default()).await, [id]);
    }

    async fn content_that_is_not_retained_goes_with_the_final_outcome(store) {
        let store = with_content(store, |content| content.retain = false).await;
        let id = store.accept(store.message()).await.message_id;
        let before = store.detail(id).await.expect("the message is recorded");
        assert_eq!(recorded(&before), &content("Hello world"));
        deliver_all(&store).await;
        let after = store.detail(id).await.expect("the message is recorded");
        assert_eq!(after.content, RecordedContent::NotRecorded);
    }

    async fn a_subject_is_stored_only_when_allowed(store) {
        let store = with_content(store, |content| content.store_subject = false).await;
        let message = AcceptedMessage { content: Some(content("Private subject")), ..store.message() };
        let id = store.accept(message).await.message_id;
        let detail = store.detail(id).await.expect("the message is recorded");
        assert_eq!(detail.summary.subject, None);
        assert_eq!(recorded(&detail), &MessageContent { subject: None, ..content("") });
        let query = MessageQuery { subject_contains: Some("Private".to_owned()), ..MessageQuery::default() };
        assert!(search(&store, query).await.is_empty());
    }

    async fn long_bodies_are_cut_between_characters_and_flagged(store) {
        let store = with_content(store, |content| content.max_stored_body_bytes = 101).await;
        let long = MessageContent {
            text: Some("é".repeat(500)),
            html: Some("<p>short</p>".to_owned()),
            ..content("s")
        };
        let id = store.accept(AcceptedMessage { content: Some(long.clone()), ..store.message() }).await.message_id;
        let detail = store.detail(id).await.expect("the message is recorded");
        assert_eq!(recorded(&detail), &MessageContent { text: Some("é".repeat(50)), truncated: true, ..long });
    }

    async fn bodies_round_trip_exactly(store) {
        let bodies = [
            (Some(format!("Café über € 😀 line two\r\n{}", "x".repeat(3000))), Some("<p>Héllo</p>".to_owned())),
            (Some(String::new()), None),
            (None, None),
        ];
        for (text, html) in bodies {
            let sent = MessageContent { text, html, ..content("Subj é") };
            let message = AcceptedMessage { content: Some(sent.clone()), ..store.message() };
            let id = store.accept(message).await.message_id;
            let detail = store.detail(id).await.expect("the message is recorded");
            assert_eq!(recorded(&detail), &sent);
        }
    }

    async fn stored_bytes_are_reported_per_tenant_and_sending_domain(store) {
        let domain = ids::new_id();
        for (tenant_id, sending_domain_id) in [(TENANT_A, Some(domain)), (TENANT_A, None), (TENANT_B, None)] {
            store.accept(AcceptedMessage { tenant_id, sending_domain_id, ..store.message() }).await;
        }

        let day = eggmail_storage::instants::day_number(START);
        let usage = store.history.stored_bytes(day).await.expect("the usage is readable");
        let mut owners: Vec<_> = usage.iter().map(|usage| (usage.tenant_id, usage.domain_id)).collect();
        owners.sort();
        assert_eq!(owners, [(TENANT_A, None), (TENANT_A, Some(domain)), (TENANT_B, None)]);
        assert!(usage.iter().all(|usage| usage.bytes > 0));
        assert!(store.history.stored_bytes(day - 1).await.expect("the usage is readable").is_empty());
    }
}

on_every_store! {
    async fn without_history_nothing_about_a_message_is_recorded(store) {
        if store.is_full() {
            return;
        }

        let message = AcceptedMessage {
            retain_raw: true,
            tags: vec!["welcome".to_owned()],
            ..about(&store, "<a@x>", &[ALICE])
        };
        let id = store.accept(message).await.message_id;
        let delivery = store.claim_with(Claim::default()).await;
        store.record(&only(delivery), DeliveryOutcome::Delivered).await;
        assert_eq!(attach(&store, "<a@x>", bounce(START, ALICE)).await, None);
        let tagged = MessageQuery { tag: Some("welcome".to_owned()), ..MessageQuery::default() };
        for query in [MessageQuery::default(), tagged] {
            assert_eq!(store.history.search(&query).await.expect("the history is readable"), Page::empty());
        }

        assert_eq!(store.detail(id).await, None);
        assert!(store.events(id).await.is_empty());
        assert_eq!(store.retained(TENANT_A, id).await, None);
        let rows = store.hourly(Some(TENANT_A)).await;
        assert_eq!((count(&rows, StatCounter::Accepted), count(&rows, StatCounter::Delivered)), (1, 1));
        assert_eq!(store.recent_events(None, 10).await.len(), 1);
        store.clock.advance(100 * DAY);
        assert!(!store.maintain().await.iter().any(|report| report.job.starts_with("partitions")));
    }
}
