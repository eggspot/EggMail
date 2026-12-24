use std::time::Duration;

use eggmail_storage::records::{MessageEvent, MessageEventType};
use eggmail_testkit::{HostAnswer, HostBehaviour, HostedMessage, Moment};

use crate::lab::{Lab, LabOptions};
use crate::rig::MINUTE;

fn all_recipients(messages: &[HostedMessage]) -> Vec<&str> {
    let mut recipients: Vec<_> = messages.iter().flat_map(|message| &message.recipients).map(String::as_str).collect();
    recipients.sort_unstable();
    recipients
}

fn recipients_of(events: &[MessageEvent]) -> Vec<&str> {
    let mut recipients: Vec<_> = events.iter().filter_map(|event| event.recipient.as_deref()).collect();
    recipients.sort_unstable();
    recipients
}

#[tokio::test]
async fn each_recipient_of_a_transaction_gets_its_own_outcome_and_only_the_deferred_one_is_sent_again() {
    let (lab, host) = Lab::with_default_host().await;
    host.answer_with(|moment| match moment {
        Moment::Recipient("gone@dest.example") => Some(HostAnswer::reply("550 5.1.1 User unknown")),
        Moment::Recipient("grey@dest.example") => Some(HostAnswer::reply("450 4.2.0 Greylisted")),
        _ => None,
    });
    let message_id = lab.rig.send_to(&["ok@dest.example", "gone@dest.example", "grey@dest.example"]).await;
    lab.rig.event(message_id, MessageEventType::Delivered).await;
    lab.rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!(host.only_message().recipients, ["ok@dest.example"]);
    assert!(lab.rig.is_suppressed("gone@dest.example").await);
    assert!(!lab.rig.is_suppressed("grey@dest.example").await);

    host.answer_normally();
    lab.retry(message_id).await;
    let delivered = lab.rig.wait_for(message_id, MessageEventType::Delivered, 2).await;
    assert_eq!(recipients_of(&delivered), ["grey@dest.example", "ok@dest.example"]);
    assert_eq!(host.messages()[1].recipients, ["grey@dest.example"]);
}

#[tokio::test]
async fn a_host_that_takes_two_recipients_at_a_time_gets_the_others_later() {
    let behaviour = HostBehaviour { max_recipients: Some(2), ..HostBehaviour::default() };
    let (lab, host) = Lab::with_host(LabOptions::default(), behaviour).await;
    let recipients = ["a@dest.example", "b@dest.example", "c@dest.example", "d@dest.example", "e@dest.example"];
    let message_id = lab.rig.send_to(&recipients).await;
    lab.advance_until_delivered(message_id, 5, MINUTE).await;
    let messages = host.messages();
    assert!(messages.iter().all(|message| message.recipients.len() <= 2));
    assert_eq!(all_recipients(&messages), recipients);
    assert!(!lab.rig.has_event(message_id, MessageEventType::Bounced).await);
    for recipient in recipients {
        assert!(!lab.rig.is_suppressed(recipient).await);
    }
}

#[tokio::test]
async fn a_host_that_leaves_among_the_recipients_defers_them_all_and_nothing_was_sent() {
    let (lab, host) = Lab::with_default_host().await;
    host.answer_with(|moment| {
        let leaving = || HostAnswer::reply("421 4.3.2 System shutting down").then(HostAnswer::close());
        (moment == Moment::Recipient("b@dest.example")).then(leaving)
    });
    let recipients = ["a@dest.example", "b@dest.example", "c@dest.example"];
    let message_id = lab.rig.send_to(&recipients).await;
    let deferred = lab.rig.wait_for(message_id, MessageEventType::Deferred, 3).await;
    assert!(deferred.iter().all(|event| event.smtp_code == Some(421)), "{deferred:?}");
    assert!(host.messages().is_empty() && !lab.may_have_arrived_twice(message_id).await);

    host.answer_normally();
    lab.retry(message_id).await;
    lab.rig.wait_for(message_id, MessageEventType::Delivered, 3).await;
    assert_eq!(all_recipients(&[host.only_message()]), recipients);
}

#[tokio::test]
async fn a_transaction_without_an_accepted_recipient_leaves_the_connection_usable() {
    let (lab, host) = Lab::with_default_host().await;
    host.answer_with(|moment| {
        (moment == Moment::Recipient("later@dest.example")).then(|| HostAnswer::reply("450 4.2.0 Greylisted"))
    });
    lab.defer("later@dest.example").await;
    lab.deliver("now@dest.example").await;
    assert_eq!(host.messages().len(), 1);
    assert!(host.only_conversation().verbs().contains(&"RSET"));
}

#[tokio::test]
async fn each_domain_of_a_message_gets_its_own_transaction_at_its_own_host() {
    let (lab, host) = Lab::with_default_host().await;
    let other = lab.add_host("mx.two.example", HostBehaviour::default()).await;
    lab.rig.dns.mx("two.example", 10, "mx.two.example");
    let message_id = lab.rig.send_to(&["a@dest.example", "b@two.example", "c@dest.example"]).await;
    lab.rig.wait_for(message_id, MessageEventType::Delivered, 3).await;
    assert_eq!(all_recipients(&[host.only_message()]), ["a@dest.example", "c@dest.example"]);
    assert_eq!(other.only_message().recipients, ["b@two.example"]);
}

#[tokio::test]
async fn messages_sent_at_once_to_one_host_arrive_once_each() {
    let (lab, host) = Lab::with_default_host().await;
    let recipients: Vec<_> = (10..30).map(|index| format!("r{index}@dest.example")).collect();
    let mut message_ids = Vec::new();
    for recipient in &recipients {
        message_ids.push(lab.rig.send_to(&[recipient]).await);
    }

    for message_id in message_ids {
        lab.advance_until_delivered(message_id, 1, Duration::from_secs(3)).await;
    }

    assert_eq!(all_recipients(&host.messages()), recipients);
}
