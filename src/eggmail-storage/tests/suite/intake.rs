use std::time::Duration;

use eggmail_core::ids;
use eggmail_storage::records::{
    AcceptedMessage, DeliveryAttempt, DeliveryOutcome, IdempotencyKey, IntakeResult, MessageQuery, MessageSource,
    Page, RecordedContent, StatCounter, UsedIdempotencyKey,
};
use eggmail_storage::{StorageErrorKind, instants};
use time::macros::datetime;
use uuid::Uuid;

use crate::harness::{
    Claim, DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, address, content, count, key, only, recorded, sorted, together,
};

const IDS_OF_OTHER_VERSIONS: [&str; 4] = [
    "ffffffff-ffff-ffff-ffff-ffffffffffff",
    "f82354e1-c8e3-4b2e-82da-d07d476795df",
    "00000000-0000-0000-0000-000000000000",
    "e6f0a1b2-0000-4000-8000-000000000000",
];

fn fingerprinted(name: &str, fingerprint: &str) -> Option<IdempotencyKey> {
    Some(IdempotencyKey { key: name.to_owned(), fingerprint: Some(fingerprint.to_owned()), lifetime: None })
}

on_every_store! {
    async fn accepting_creates_one_delivery_per_recipient_with_all_fields(store) {
        let message = store.message_to(&["a@example.org", "b@example.net"]);
        let message = store
            .accept(AcceptedMessage {
                envelope_from: address("Sender.Name@example.com"),
                expires_at: START + 3 * HOUR,
                ..message
            })
            .await;
        let claimed = store.claim().await;
        assert_eq!(
            sorted(claimed.iter().map(|delivery| delivery.delivery_id)),
            sorted(message.recipients.iter().map(|recipient| recipient.delivery_id))
        );
        for delivery in &claimed {
            assert_eq!(delivery.message_id, message.message_id);
            assert_eq!(delivery.tenant_id, TENANT_A);
            assert_eq!(delivery.envelope_from.as_str(), "Sender.Name@example.com");
            assert_eq!(delivery.attempt, 0);
            assert_eq!(delivery.created_at, START);
            assert_eq!(delivery.expires_at, START + 3 * HOUR);
            assert_eq!(delivery.sending_domain.as_deref(), Some("example.com"));
            assert_eq!(delivery.source, MessageSource::Api);
            assert!(!delivery.possible_duplicate);
            assert_eq!(delivery.last_error, None);
        }

        let recipients =
            claimed.iter().map(|delivery| (delivery.recipient.as_str(), delivery.recipient_domain.as_str()));
        assert_eq!(sorted(recipients), [("a@example.org", "example.org"), ("b@example.net", "example.net")]);
    }

    async fn the_headers_utf8_flag_reaches_every_delivery_and_survives_a_reschedule(store) {
        let flagged = store.message_to(&["a@example.org", "b@example.net"]);
        store.accept(AcceptedMessage { headers_utf8: true, ..flagged }).await;
        store.accept_to(&["c@example.org"]).await;
        let claimed = store.claim_with(Claim { lease: HOUR, ..Claim::default() }).await;
        let flags = claimed.iter().map(|delivery| (delivery.recipient.local_part(), delivery.headers_utf8));
        assert_eq!(sorted(flags), [("a", true), ("b", true), ("c", false)]);

        let flagged = claimed.iter().find(|delivery| delivery.headers_utf8).expect("a flagged delivery");
        store.defer(flagged, START + MINUTE).await;
        store.clock.advance(2 * MINUTE);
        let again = store.claim_one().await;
        assert_eq!((again.delivery_id, again.headers_utf8), (flagged.delivery_id, true));
    }

    async fn the_raw_message_is_stored_byte_for_byte(store) {
        let message = store.message();
        let message = store.accept(AcceptedMessage { raw: store.raw(300_000), ..message }).await;
        assert_eq!(store.raw_of(message.message_id).await, Some(message.raw));
        assert_eq!(store.raw_of(ids::new_id()).await, None);
    }

    async fn the_null_reverse_path_and_international_addresses_round_trip(store) {
        let message = store.message_to(&["пользователь@example.org"]);
        store.accept(AcceptedMessage { envelope_from: address(""), ..message }).await;
        let delivery = store.claim_one().await;
        assert!(delivery.envelope_from.is_null());
        assert_eq!(delivery.recipient.local_part(), "пользователь");
    }

    async fn a_message_needs_a_recipient_and_a_time_ordered_id(store) {
        let without_recipients = store.message_to(&[]);
        let with_random_id = AcceptedMessage { message_id: Uuid::new_v4(), ..store.message() };
        for message in [without_recipients, with_random_id] {
            let error = store.queue.accept(message).await.expect_err("the message is refused");
            assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
        }
    }

    async fn an_idempotency_key_returns_the_original_message_and_creates_nothing(store) {
        let first = store.accept(AcceptedMessage { idempotency: key("key-1"), ..store.message() }).await;
        let second = store.message_to(&["other@example.org", "other2@example.org"]);
        let second = AcceptedMessage { idempotency: key("key-1"), ..second };
        let second_id = second.message_id;
        let result = store.queue.accept(second).await.expect("the key is known");
        let original = IntakeResult::DuplicateIdempotencyKey { message_id: first.message_id, fingerprint: None };
        assert_eq!(result, original);
        assert_eq!(store.raw_of(second_id).await, None);
        assert_eq!(store.claim().await.len(), 1);
        let statistics = store.queue_statistics().await;
        assert_eq!(statistics.spool_bytes, first.raw.len() as i64);
    }

    async fn a_duplicate_reports_the_fingerprint_stored_with_the_original_request(store) {
        let first = AcceptedMessage { idempotency: fingerprinted("fp", "sha256:aaa"), ..store.message() };
        let first = store.accept(first).await;
        let original = IntakeResult::DuplicateIdempotencyKey {
            message_id: first.message_id,
            fingerprint: Some("sha256:aaa".to_owned()),
        };
        for fingerprint in ["sha256:aaa", "sha256:bbb"] {
            let again = AcceptedMessage { idempotency: fingerprinted("fp", fingerprint), ..store.message() };
            assert_eq!(store.queue.accept(again).await.expect("the key is known"), original);
        }

        assert_eq!(store.claim().await.len(), 1);
    }

    async fn a_duplicate_of_a_key_without_a_fingerprint_reports_none(store) {
        store.accept(AcceptedMessage { idempotency: key("nofp"), ..store.message() }).await;
        let again = AcceptedMessage { idempotency: fingerprinted("nofp", "sha256:ccc"), ..store.message() };
        let result = store.queue.accept(again).await.expect("the key is known");
        assert!(matches!(result, IntakeResult::DuplicateIdempotencyKey { fingerprint: None, .. }));
    }

    async fn an_expired_key_can_be_used_again_and_stores_the_new_fingerprint(store) {
        store.accept(AcceptedMessage { idempotency: fingerprinted("old", "sha256:old"), ..store.message() }).await;
        store.clock.advance(23 * HOUR);
        let early = AcceptedMessage { idempotency: key("old"), ..store.message() };
        assert!(!store.queue.accept(early).await.expect("the key is known").is_accepted());
        store.clock.advance(2 * HOUR);
        store.accept(AcceptedMessage { idempotency: fingerprinted("old", "sha256:new"), ..store.message() }).await;
        let again = AcceptedMessage { idempotency: key("old"), ..store.message() };
        let result = store.queue.accept(again).await.expect("the key is known");
        let IntakeResult::DuplicateIdempotencyKey { fingerprint, .. } = result else {
            panic!("the key was reused");
        };
        assert_eq!(fingerprint.as_deref(), Some("sha256:new"));
    }

    async fn a_used_key_is_known_to_its_tenant_until_it_expires(store) {
        let first = AcceptedMessage { idempotency: fingerprinted("sent", "sha256:aaa"), ..store.message() };
        let first = store.accept(first).await;
        let used = UsedIdempotencyKey { message_id: first.message_id, fingerprint: Some("sha256:aaa".to_owned()) };
        let queue = store.queue.clone();
        for (tenant_id, key, expected) in [
            (first.tenant_id, "sent", Some(&used)),
            (first.tenant_id, "other", None),
            (ids::new_id(), "sent", None),
        ] {
            let found = queue.used_idempotency_key(tenant_id, key).await.expect("the keys are readable");
            assert_eq!(found.as_ref(), expected, "{key}");
        }

        store.clock.advance(25 * HOUR);
        let expired = queue.used_idempotency_key(first.tenant_id, "sent").await;
        assert_eq!(expired.expect("the keys are readable"), None);
    }

    async fn a_key_with_its_own_lifetime_outlives_the_default_one(store) {
        let year = IdempotencyKey { key: "forward-1".to_owned(), fingerprint: None, lifetime: Some(366 * DAY) };
        let first = store.accept(AcceptedMessage { idempotency: Some(year), ..store.message() }).await;
        let original = IntakeResult::DuplicateIdempotencyKey { message_id: first.message_id, fingerprint: None };
        for passed in [30 * HOUR, 300 * DAY] {
            store.clock.advance(passed);
            store.maintenance.run(store.now()).await.expect("maintenance runs");
            let again = AcceptedMessage { idempotency: key("forward-1"), ..store.message() };
            assert_eq!(store.queue.accept(again).await.expect("the key is known"), original);
        }

        store.clock.advance(70 * DAY);
        store.accept(AcceptedMessage { idempotency: key("forward-1"), ..store.message() }).await;
    }

    async fn idempotency_keys_belong_to_one_tenant(store) {
        store.accept(AcceptedMessage { idempotency: key("same"), ..store.message() }).await;
        let of_other_tenant =
            AcceptedMessage { tenant_id: TENANT_B, idempotency: key("same"), ..store.message() };
        store.accept(of_other_tenant).await;
        let again = AcceptedMessage { idempotency: key("same"), ..store.message() };
        assert!(!store.queue.accept(again).await.expect("the key is known").is_accepted());
    }

    async fn concurrent_messages_are_all_accepted(store) {
        let messages: Vec<_> = (0..150)
            .map(|number| {
                let message = store.message_to(&[format!("r{number}@example.org").as_str()]);
                AcceptedMessage { raw: store.raw(1024), ..message }
            })
            .collect();
        together(messages.into_iter().map(|message| store.accept(message))).await;
        let statistics = store.queue_statistics().await;
        assert_eq!((statistics.queued, statistics.spool_bytes), (150, 150 * 1024));
    }

    async fn concurrent_messages_with_one_key_create_exactly_one_message(store) {
        let attempts: Vec<_> =
            (0..20).map(|_| AcceptedMessage { idempotency: key("race"), ..store.message() }).collect();
        let results = together(attempts.into_iter().map(|message| store.queue.accept(message))).await;
        let results: Vec<_> = results.into_iter().map(|result| result.expect("the message is answered")).collect();
        let winners: Vec<Uuid> =
            results.iter().filter(|result| result.is_accepted()).map(IntakeResult::message_id).collect();
        let winner = only(winners);
        assert!(results.iter().all(|result| result.message_id() == winner));
        assert_eq!(store.claim().await.len(), 1);
    }

    async fn accepted_recipients_are_counted_per_recipient_domain(store) {
        let message = store.message_to(&["a@one.example", "b@one.example", "c@two.example"]);
        store.accept(AcceptedMessage { sending_domain: Some("s.example".to_owned()), ..message }).await;
        let rows = store.hourly(Some(TENANT_A)).await;
        assert!(rows.iter().all(|row| row.sending_domain == "s.example"));
        assert!(rows.iter().all(|row| row.period_start == datetime!(2026-10-12 12:00 UTC)));
        let counts = rows.iter().map(|row| (row.recipient_domain.as_str(), row.counts.get(StatCounter::Accepted)));
        assert_eq!(sorted(counts), [("one.example", 2), ("two.example", 1)]);
        assert_eq!(count(&rows, StatCounter::Delivered), 0);
    }

    async fn content_is_recorded_only_when_history_is_kept(store) {
        let message = store.message_to(&["a@example.org", "b@example.org"]);
        let message =
            store.accept(AcceptedMessage { content: Some(content("Quarterly report")), ..message }).await;
        let detail = store.detail(message.message_id).await;
        let query = MessageQuery { tenant_id: Some(TENANT_A), ..MessageQuery::default() };
        let page = store.history.search(&query).await.expect("the history is readable");
        if !store.is_full() {
            assert_eq!(detail, None);
            assert_eq!(page, Page::empty());
            assert!(store.events(message.message_id).await.is_empty());
            return;
        }

        let detail = detail.expect("the message is recorded");
        assert_eq!(recorded(&detail), &content("Quarterly report"));
        assert_eq!(sorted(detail.recipients.clone()), ["a@example.org", "b@example.org"]);
        assert_eq!(detail.summary.recipient_count, 2);
        assert_eq!(detail.summary.status, "queued");
        assert_eq!(detail.summary.size, message.raw.len() as i64);
        assert_eq!(page.items, [detail.summary]);
    }

    async fn a_message_id_is_accepted_once(store) {
        let message = store.accept(store.message()).await;
        store.queue.accept(message).await.expect_err("the id is taken");
        assert_eq!(store.claim().await.len(), 1);
    }

    async fn reading_an_unknown_message_answers_nothing_whatever_the_id(store) {
        store.accept(store.message()).await;
        for id in IDS_OF_OTHER_VERSIONS.map(|id| id.parse::<Uuid>().expect("a UUID")) {
            assert_eq!(store.detail(id).await, None, "{id}");
            assert!(store.events(id).await.is_empty(), "{id}");
            assert_eq!(store.retained(TENANT_A, id).await, None, "{id}");
            assert_eq!(store.raw_of(id).await, None, "{id}");
            let cancelled = store.queue.cancel(TENANT_A, id, None, store.now(), None).await;
            let cancelled = cancelled.expect("nothing is cancelled");
            assert_eq!((cancelled.cancelled.len(), cancelled.waiting), (0, 0), "{id}");
        }
    }

    async fn an_attempt_of_an_unknown_delivery_changes_nothing(store) {
        let attempt = DeliveryAttempt::new(ids::new_id(), DeliveryOutcome::Delivered, store.now());
        store.record_attempt(attempt).await;
    }
}

on_full_stores! {
    async fn a_message_without_content_says_that_none_was_recorded(store) {
        let message = store.accept(AcceptedMessage { content: None, ..store.message() }).await;
        let detail = store.detail(message.message_id).await.expect("the message is recorded");
        assert_eq!(detail.content, RecordedContent::NotRecorded);
    }
}

#[test]
fn the_day_of_any_id_is_a_number() {
    let largest_day = ((1_i64 << 48) - 1) / i64::try_from(Duration::from_secs(86_400).as_millis()).expect("fits");
    assert_eq!(instants::day_of(Uuid::nil()), 0);
    assert_eq!(instants::day_of(Uuid::max()), largest_day);
    assert_eq!(instants::day_of(ids::new_id_at(START)), instants::day_number(START));
}
