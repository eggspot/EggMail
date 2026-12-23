use std::sync::Arc;
use std::time::Duration;

use eggmail_policy::{ThrottleLimits, ThrottleOptions};
use eggmail_storage::records::{MessageEventType, QueueStatistics};
use eggmail_testkit::{FakeMailHost, Gate, HostAnswer, HostBehaviour, Moment};

use crate::lab::{Lab, LabOptions};
use crate::rig::{MINUTE, Mail, RECIPIENT, eventually};

const GMAIL_RATE_LIMIT: &str = "421 4.7.28 [203.0.113.7] Gmail has detected an unusual rate of unsolicited mail \
    originating from your IP address. To protect our users from spam, mail sent from your IP address has been \
    temporarily rate limited.";
const SLOW_DOWN_REPLIES: [&str; 4] = [
    "451 4.7.500 Server busy. Please try again later from [203.0.113.7]. (S77)",
    "451 4.7.650 The mail server [203.0.113.7] has been temporarily rate limited due to IP reputation.",
    "450 4.7.1 Error: too much mail from 203.0.113.7",
    "450 Rate limit exceeded",
];

fn refuse_recipients(host: &FakeMailHost, reply: &'static str) {
    host.answer_with(move |moment| matches!(moment, Moment::Recipient(_)).then(|| HostAnswer::reply(reply)));
}

fn is_slower_than_at_first(lab: &Lab) -> bool {
    let now = lab.rig.services.throttle.snapshot("dest.example").expect("a known destination").limits;
    let initial = ThrottleOptions::default().initial;
    now.connections < initial.connections && now.messages_per_minute < initial.messages_per_minute
}

fn refuse_messages(host: &FakeMailHost, reply: &'static str) {
    host.answer_with(move |moment| (moment == Moment::EndOfData).then(|| HostAnswer::reply(reply)));
}

#[tokio::test]
async fn a_greylisted_message_waits_for_the_shortest_greylisting_time_and_not_less() {
    let replies = [
        "450 4.2.0 <rcpt@dest.example>: Recipient address rejected: Greylisted, see http://postgrey.example/help",
        "450 Greylisted, please try again later",
    ];
    for reply in replies {
        let (lab, host) = Lab::with_default_host().await;
        refuse_recipients(&host, reply);
        let (message_id, deferred) = lab.defer(RECIPIENT).await;
        assert_eq!(deferred.smtp_code, Some(450));
        assert_eq!(lab.retry_wait(message_id, 1).await, 5 * MINUTE);

        host.answer_normally();
        lab.advance(4 * MINUTE);
        lab.settle().await;
        assert!(host.messages().is_empty() && !lab.has_ended(message_id).await);

        lab.advance(MINUTE);
        lab.rig.event(message_id, MessageEventType::Delivered).await;
        assert_eq!(host.only_message().recipients, [RECIPIENT]);
        assert!(!lab.rig.is_suppressed(RECIPIENT).await);
    }
}

#[tokio::test]
async fn a_refusal_after_the_data_is_retried_at_the_time_the_host_asks_for_and_nothing_is_in_doubt() {
    let hints = [
        ("451 4.7.1 Greylisted, please try again in 300 seconds", 5 * MINUTE),
        ("451 4.3.0 Temporary system problem, please try again in 3600 seconds", 60 * MINUTE),
    ];
    for (reply, wait) in hints {
        let (lab, host) = Lab::with_default_host().await;
        refuse_messages(&host, reply);
        let (message_id, _) = lab.defer(RECIPIENT).await;
        assert_eq!(lab.retry_wait(message_id, 1).await, wait, "{reply}");
        host.answer_normally();
        lab.retry_and_deliver(message_id).await;
        assert_eq!(host.messages().len(), 1);
        assert!(!lab.may_have_arrived_twice(message_id).await);
    }
}

#[tokio::test]
async fn a_message_that_expires_while_it_waits_is_not_offered_again() {
    let (lab, host) = Lab::with_default_host().await;
    refuse_recipients(&host, "450 4.2.0 Greylisted");
    let message_id = lab.rig.send(Mail { lifetime: 60 * MINUTE, ..Mail::to(&[RECIPIENT]) }).await;
    lab.retry_wait(message_id, 1).await;
    lab.advance(120 * MINUTE);
    lab.rig.event(message_id, MessageEventType::Expired).await;
    assert_eq!(host.connection_count(), 1);
}

#[tokio::test]
async fn a_rate_limit_holds_the_message_for_ten_minutes_and_slows_the_destination_down() {
    for reply in SLOW_DOWN_REPLIES {
        let (lab, host) = Lab::with_default_host().await;
        host.answer_with(move |moment| {
            matches!(moment, Moment::Sender { .. }).then(|| HostAnswer::reply(reply))
        });
        let (message_id, _) = lab.defer(RECIPIENT).await;
        assert_eq!(lab.retry_wait(message_id, 1).await, 10 * MINUTE, "{reply}");
        assert!(is_slower_than_at_first(&lab), "{reply}");
        host.answer_normally();
        lab.retry_and_deliver(message_id).await;
        assert_eq!(host.messages().len(), 1);
    }
}

#[tokio::test]
async fn repeated_rate_limits_stretch_the_wait_to_eight_hours_at_most() {
    let (lab, host) = Lab::with_default_host().await;
    host.answer_with(|moment| {
        let leaving = || HostAnswer::reply(GMAIL_RATE_LIMIT).then(HostAnswer::close());
        matches!(moment, Moment::Recipient(_)).then(leaving)
    });
    let (message_id, deferred) = lab.defer(RECIPIENT).await;
    assert_eq!((deferred.smtp_code, deferred.enhanced_code.as_deref()), (Some(421), Some("4.7.28")));
    assert!(is_slower_than_at_first(&lab));

    let mut waits = Vec::new();
    for deferrals in 1..=7 {
        let wait = lab.retry_wait(message_id, deferrals).await;
        waits.push(wait.as_secs() / 60);
        lab.advance(wait);
    }

    assert_eq!(waits, [10, 10, 30, 60, 120, 240, 480]);
    assert!(host.messages().is_empty());
}

fn hold_messages_behind(host: &FakeMailHost, gate: &Arc<Gate>) {
    let gate = Arc::clone(gate);
    gate.close();
    host.answer_with(move |moment| {
        (moment == Moment::EndOfData).then(|| HostAnswer::reply("250 2.0.0 Ok: queued").behind(&gate))
    });
}

#[tokio::test]
async fn messages_beyond_the_connection_limit_of_a_destination_wait_without_an_attempt() {
    let limits = ThrottleLimits { connections: 2, messages_per_minute: 600.0 };
    let throttle = ThrottleOptions { ceiling: limits, initial: limits, ..ThrottleOptions::default() };
    let options = LabOptions { throttle, ..LabOptions::default() };
    let (lab, host) = Lab::with_host(options, HostBehaviour::default()).await;
    let gate = Arc::new(Gate::default());
    hold_messages_behind(&host, &gate);
    let mut message_ids = Vec::new();
    for index in 0..5 {
        message_ids.push(lab.rig.send_to(&[&format!("r{index}@dest.example")]).await);
    }

    let is_settled = async || {
        let QueueStatistics { queued, leased, .. } = lab.rig.queue().await;
        (leased, queued) == (2, 3) && host.connection_count() == 2
    };
    eventually("two messages are under way and three wait", is_settled).await;
    lab.settle().await;
    assert_eq!(host.connection_count(), 2);
    for message_id in &message_ids {
        assert!(!lab.rig.has_event(*message_id, MessageEventType::Deferred).await);
    }

    gate.open();
    for message_id in message_ids {
        lab.advance_until_delivered(message_id, 1, Duration::from_secs(3)).await;
    }

    assert_eq!(host.messages().len(), 5);
    assert!(host.most_open_connections() <= 2);
}

#[tokio::test]
async fn a_host_that_refuses_a_second_connection_gets_the_rest_later() {
    let behaviour = HostBehaviour { max_connections: Some(1), ..HostBehaviour::default() };
    let (lab, host) = Lab::with_host(LabOptions::default(), behaviour).await;
    let gate = Arc::new(Gate::default());
    hold_messages_behind(&host, &gate);
    let first = lab.rig.send_to(&["first@dest.example"]).await;
    gate.reached().await;
    let mut refused = Vec::new();
    for recipient in ["second@dest.example", "third@dest.example"] {
        let (message_id, deferred) = lab.defer(recipient).await;
        assert_eq!(deferred.smtp_code, Some(421));
        assert!(deferred.message.expect("the reply").contains("Too many connections"));
        refused.push(message_id);
    }

    gate.open();
    lab.rig.event(first, MessageEventType::Delivered).await;
    for message_id in refused {
        lab.advance_until_delivered(message_id, 1, MINUTE).await;
    }

    let mut recipients: Vec<_> = host.messages().into_iter().flat_map(|message| message.recipients).collect();
    recipients.sort();
    assert_eq!(recipients, ["first@dest.example", "second@dest.example", "third@dest.example"]);
}
