use eggmail_core::ids;
use eggmail_storage::records::{
    DeliveryAttempt, DeliveryOutcome, MessageEventType, MessageSource, StatCounter, SuppressionReason,
};
use eggmail_storage::rules::attempt_plan::{AttemptPlan, QueueChange, QueuedDelivery};
use eggmail_storage::rules::message_status::{self, DeliveryCounts};
use eggmail_storage::rules::{message_id_key, webhook_subscriptions};
use eggmail_storage::{instants, text};
use eggmail_testkit::Random;
use time::OffsetDateTime;
use time::macros::datetime;

use crate::harness::{MINUTE, TENANT_A};

const AT: OffsetDateTime = datetime!(2026-10-12 12:00 UTC);

fn delivery() -> QueuedDelivery {
    QueuedDelivery {
        delivery_id: ids::new_id(),
        message_id: ids::new_id(),
        tenant_id: TENANT_A,
        recipient: "a@x.example".to_owned(),
        recipient_domain: "x.example".to_owned(),
        sending_domain: Some("s.example".to_owned()),
        source: MessageSource::Api,
        attempt: 0,
        possible_duplicate: false,
    }
}

fn answered(outcome: DeliveryOutcome) -> DeliveryAttempt {
    DeliveryAttempt {
        smtp_code: Some(550),
        enhanced_code: Some("5.1.1".to_owned()),
        message: Some("secret".to_owned()),
        ..DeliveryAttempt::new(ids::new_id(), outcome, AT)
    }
}

fn event_types(plan: &AttemptPlan) -> Vec<MessageEventType> {
    plan.events.iter().map(|event| event.event_type).collect()
}

fn reference_key(header_value: &str) -> Option<String> {
    let id = match header_value.find('<') {
        Some(open) => match header_value[open + 1..].find('>') {
            Some(length) => &header_value[open + 1..open + 1 + length],
            None => header_value,
        },
        None => header_value,
    };
    let key = id.split_whitespace().collect::<String>().to_lowercase();
    (!key.is_empty() && key.len() <= message_id_key::MAX_BYTES).then_some(key)
}

#[test]
fn a_delivered_message_is_final_and_its_answer_is_not_repeated_in_the_recent_events() {
    let plan = AttemptPlan::new(&answered(DeliveryOutcome::Delivered), &delivery());
    assert!(plan.is_final() && plan.delivered && !plan.failed);
    assert_eq!(plan.counters, [StatCounter::Delivered]);
    assert_eq!(plan.recent_events.len(), 1);
    assert_eq!(plan.recent_events[0].event_type, "delivered");
    assert_eq!(plan.recent_events[0].detail.as_deref(), Some("550 5.1.1"));
    assert_eq!(plan.events[0].message.as_deref(), Some("secret"));
}

#[test]
fn a_deferred_message_is_rescheduled_with_its_error() {
    let next_attempt_at = AT + MINUTE;
    let plan = AttemptPlan::new(&answered(DeliveryOutcome::Deferred { next_attempt_at }), &delivery());
    let last_error = Some("550 5.1.1 secret".to_owned());
    assert_eq!(plan.queue_change, QueueChange::Reschedule { due_at: next_attempt_at, last_error });
    assert!(!plan.is_final());
    assert_eq!(plan.counters, [StatCounter::Deferred]);
}

#[test]
fn a_held_message_is_no_attempt() {
    let next_attempt_at = AT + MINUTE;
    let plan = AttemptPlan::new(&answered(DeliveryOutcome::Held { next_attempt_at }), &delivery());
    let last_error = Some("550 5.1.1 secret".to_owned());
    assert_eq!(plan.queue_change, QueueChange::Hold { due_at: next_attempt_at, last_error });
    assert!(!plan.counts_as_attempt() && plan.events.is_empty() && plan.counters.is_empty());
}

#[test]
fn a_complaint_counts_as_a_bounce_and_a_complaint() {
    let suppress = Some(SuppressionReason::Complaint);
    let attempt = DeliveryAttempt { suppress, ..answered(DeliveryOutcome::Failed) };
    let plan = AttemptPlan::new(&attempt, &delivery());
    assert_eq!(plan.counters, [StatCounter::HardBounce, StatCounter::Complained]);
    assert_eq!(event_types(&plan), [MessageEventType::Bounced, MessageEventType::Complained]);
}

#[test]
fn a_delivery_aborted_by_a_switch_goes_back_with_its_doubt() {
    let attempt = DeliveryAttempt { possible_duplicate: true, ..answered(DeliveryOutcome::AbortedBySwitch) };
    let plan = AttemptPlan::new(&attempt, &delivery());
    assert_eq!(plan.queue_change, QueueChange::Requeue);
    assert!(plan.marks_possible_duplicate && plan.counters.is_empty());
    let recent: Vec<&str> = plan.recent_events.iter().map(|event| event.event_type.as_str()).collect();
    assert_eq!(recent, ["aborted_by_switch", "possible_duplicate"]);
}

#[test]
fn a_cancelled_delivery_is_not_counted() {
    let plan = AttemptPlan::new(&answered(DeliveryOutcome::Cancelled), &delivery());
    assert!(plan.is_final() && plan.counters.is_empty());
}

#[test]
fn the_status_of_a_message_follows_its_recipients() {
    use MessageEventType::{Bounced, Delivered, Expired, Suppressed};

    for (current, [recipients, finished, delivered, failed], event, expected) in [
        ("queued", [2, 0, 0, 0], None, "deferred"),
        ("queued", [2, 1, 1, 0], Some(Delivered), "queued"),
        ("queued", [2, 2, 2, 0], Some(Delivered), "delivered"),
        ("queued", [2, 2, 1, 1], Some(Bounced), "partial"),
        ("deferred", [2, 2, 0, 2], Some(Bounced), "bounced"),
        ("deferred", [1, 1, 0, 0], Some(Expired), "expired"),
        ("queued", [1, 1, 0, 0], Some(Suppressed), "suppressed"),
        ("delivered", [1, 1, 1, 0], None, "delivered"),
    ] {
        let counts = DeliveryCounts { recipients, finished, delivered, failed };
        assert_eq!(message_status::after_attempt(current, counts, event), expected, "{current} {counts:?} {event:?}");
    }
}

#[test]
fn a_later_report_changes_only_the_status_it_contradicts() {
    use MessageEventType::{Bounced, Complained, Opened};

    for (current, recipients, event, expected) in [
        ("delivered", 1, Bounced, "bounced"),
        ("delivered", 3, Bounced, "partial"),
        ("bounced", 1, Bounced, "bounced"),
        ("delivered", 1, Complained, "complained"),
        ("partial", 3, Complained, "complained"),
        ("bounced", 1, Complained, "bounced"),
        ("delivered", 1, Opened, "delivered"),
    ] {
        assert_eq!(message_status::after_report(current, recipients, event), expected, "{current} {event:?}");
    }
}

#[test]
fn a_message_id_key_ignores_brackets_case_comments_and_folding() {
    let longest = "a".repeat(message_id_key::MAX_BYTES);
    let too_long = format!("{longest}a");
    let wide = format!("<{} {}>", "a".repeat(990), "B".repeat(20));
    for (header, key) in [
        ("<Abc@Example.COM>", Some("abc@example.com")),
        ("  <abc@example.com>  ", Some("abc@example.com")),
        ("abc@example.com", Some("abc@example.com")),
        (" abc@example.com", Some("abc@example.com")),
        ("<abc@example.com> (a comment)", Some("abc@example.com")),
        ("<abc\r\n @example.com>", Some("abc@example.com")),
        ("<É 𐐀\tX>", Some("é𐐨x")),
        ("<>", None),
        ("   ", None),
        ("", None),
        (longest.to_uppercase().as_str(), Some(longest.as_str())),
        (too_long.as_str(), None),
        (wide.as_str(), None),
    ] {
        assert_eq!(message_id_key::normalize(header).as_deref(), key, "{header}");
    }
}

#[test]
fn a_message_id_key_is_the_same_as_that_of_a_plain_implementation() {
    let mut random = Random::new(20_261_015);
    for _ in 0..20_000 {
        let length = random.below(24);
        let header = random.text("abcXYZ019@.<>() \t\r\n-_éÉİ\u{3000}𐐀𐐨", length);
        assert_eq!(message_id_key::normalize(&header), reference_key(&header), "{header:?}");
    }
}

#[test]
fn a_cut_text_keeps_whole_characters() {
    for (whole, max_bytes, expected) in
        [("héllo", 100, None), ("ééééé", 5, Some("éé")), ("a😀😀", 6, Some("a😀")), ("é", 1, Some(""))]
    {
        assert_eq!(text::truncate(whole, max_bytes), expected, "{whole}");
    }
}

#[test]
fn a_subscription_names_an_event_type_or_all_of_them() {
    let subscribed = |names: &[&str]| -> Vec<String> { names.iter().map(|name| (*name).to_owned()).collect() };
    for (names, event_type, expected) in [
        (["a", "b"].as_slice(), "b", true),
        (["*"].as_slice(), "anything", true),
        ([].as_slice(), "a", false),
        (["A"].as_slice(), "a", false),
    ] {
        assert_eq!(webhook_subscriptions::matches(&subscribed(names), event_type), expected, "{names:?}");
    }
}

#[test]
fn an_id_belongs_to_the_day_of_its_time() {
    let at = datetime!(2026-10-12 23:59:59 UTC);
    let day = instants::day_of(ids::new_id_at(at));
    assert_eq!(day, instants::day_number(at));
    assert_eq!(instants::day_start(day), datetime!(2026-10-12 00:00 UTC));
}

#[test]
fn an_hour_starts_before_every_instant_in_it() {
    for (instant, expected) in [
        (datetime!(2026-10-12 09:59:59.999 UTC), datetime!(2026-10-12 09:00 UTC)),
        (datetime!(2026-10-12 09:00 UTC), datetime!(2026-10-12 09:00 UTC)),
        (datetime!(1969-12-31 23:30 UTC), datetime!(1969-12-31 23:00 UTC)),
    ] {
        assert_eq!(instants::hour_start(instant), expected);
    }
}
