use std::time::Duration;

use eggmail_smtp_client::{ClientOptions, PoolLimits};
use eggmail_storage::records::MessageEventType;
use eggmail_testkit::{HostAnswer, HostBehaviour, Moment};

use crate::lab::{Lab, LabOptions};
use crate::rig::{MESSAGE, Mail, RECIPIENT};

const ONE: &str = "one@dest.example";
const TWO: &str = "two@dest.example";
const THREE: &str = "three@dest.example";

fn count(verbs: &[&str], verb: &str) -> usize {
    verbs.iter().filter(|known| **known == verb).count()
}

#[tokio::test]
async fn messages_share_a_connection_that_is_reset_after_each_and_checked_before_each_reuse() {
    let (lab, host) = Lab::with_default_host().await;
    for recipient in [ONE, TWO, THREE] {
        lab.deliver(recipient).await;
    }

    let conversation = host.only_conversation();
    let verbs = conversation.verbs();
    assert_eq!(host.messages().len(), 3);
    assert_eq!((count(&verbs, "EHLO"), count(&verbs, "RSET"), count(&verbs, "NOOP")), (1, 3, 2), "{verbs:?}");
}

#[tokio::test]
async fn a_connection_the_host_closed_or_no_longer_answers_on_costs_a_connection_and_never_a_message() {
    let refusals: [fn(Moment<'_>) -> Option<HostAnswer>; 2] = [
        |moment| (moment == Moment::Command("RSET")).then(HostAnswer::close),
        |moment| (moment == Moment::Command("NOOP")).then(|| HostAnswer::reply("500 5.5.1 NOOP not understood")),
    ];
    for refusal in refusals.map(Some).into_iter().chain([None]) {
        let (lab, host) = Lab::with_default_host().await;
        match refusal {
            Some(refusal) => host.answer_with(refusal),
            None => host.answer_normally(),
        }

        lab.deliver(ONE).await;
        if refusal.is_none() {
            host.drop_connections();
        }

        let message_id = lab.rig.send_to(&[TWO]).await;
        lab.rig.event(message_id, MessageEventType::Delivered).await;
        assert!(!lab.rig.has_event(message_id, MessageEventType::Deferred).await);
        assert_eq!((host.connection_count(), host.messages().len()), (2, 2));
    }
}

#[tokio::test]
async fn an_idle_connection_is_reused_only_within_the_idle_time() {
    for (idle, connections) in [(20, 1), (31, 2)] {
        let pool = PoolLimits { idle_timeout: Duration::from_secs(30), ..PoolLimits::default() };
        let options = LabOptions { pool, ..LabOptions::default() };
        let (lab, host) = Lab::with_host(options, HostBehaviour::default()).await;
        lab.deliver(ONE).await;
        lab.advance(Duration::from_secs(idle));
        lab.deliver(TWO).await;
        assert_eq!(host.connection_count(), connections, "{idle}");
        assert_eq!(count(&host.conversations()[0].verbs(), "NOOP"), 2 - connections, "{idle}");
    }
}

#[tokio::test]
async fn a_host_that_takes_two_messages_per_connection_defers_the_third_unless_the_limit_is_known() {
    let behaviour = HostBehaviour { max_messages_per_connection: Some(2), ..HostBehaviour::default() };
    let (lab, host) = Lab::with_host(LabOptions::default(), behaviour.clone()).await;
    lab.deliver(ONE).await;
    lab.deliver(TWO).await;
    let (message_id, _) = lab.defer(THREE).await;
    lab.retry_and_deliver(message_id).await;
    assert!(!lab.may_have_arrived_twice(message_id).await);
    assert_eq!((host.connection_count(), host.messages().len()), (2, 3));

    let pool = PoolLimits { max_messages_per_connection: 2, ..PoolLimits::default() };
    let (lab, host) = Lab::with_host(LabOptions { pool, ..LabOptions::default() }, behaviour).await;
    lab.deliver(ONE).await;
    lab.deliver(TWO).await;
    let message_id = lab.rig.send_to(&[THREE]).await;
    lab.rig.event(message_id, MessageEventType::Delivered).await;
    assert!(!lab.rig.has_event(message_id, MessageEventType::Deferred).await);
    assert_eq!((host.connection_count(), host.messages().len()), (2, 3));
    assert_eq!(host.conversations()[0].verbs().last(), Some(&"QUIT"));
}

#[tokio::test]
async fn commands_are_sent_ahead_only_to_a_host_that_offers_pipelining() {
    let recipients = ["a@dest.example", "b@dest.example", "c@dest.example"];
    for is_offered in [true, false] {
        let offering = HostBehaviour::default();
        let behaviour = if is_offered { offering } else { offering.without("PIPELINING") };
        let (lab, host) = Lab::with_host(LabOptions::default(), behaviour).await;
        let message_id = lab.rig.send_to(&recipients).await;
        lab.rig.wait_for(message_id, MessageEventType::Delivered, 3).await;
        assert_eq!(host.only_conversation().pipelined_commands >= 2, is_offered);
        assert!(is_offered || host.only_conversation().pipelined_commands == 0);
        let mut received = host.only_message().recipients;
        received.sort();
        assert_eq!(received, recipients);
    }
}

#[tokio::test]
async fn preferred_chunking_is_used_where_it_is_offered_and_the_message_arrives_intact_either_way() {
    let lines: String = (0..100).map(|line| format!("line {line} of a body that needs several chunks\r\n")).collect();
    let raw = format!("{MESSAGE}{lines}.leading dot\r\n..two dots\r\n.\r\nafter a lone dot\r\n");
    for is_offered in [true, false] {
        let offering = HostBehaviour::default();
        let behaviour = if is_offered { offering } else { offering.without("CHUNKING") };
        let client = ClientOptions { prefers_chunking: true, chunk_size: 1024, ..ClientOptions::default() };
        let (lab, host) = Lab::with_host(LabOptions::with_client(client), behaviour).await;
        let message_id = lab.rig.send(Mail::with_text(&raw, &[RECIPIENT])).await;
        lab.rig.event(message_id, MessageEventType::Delivered).await;
        let message = host.only_message();
        assert_eq!((message.is_chunked, message.text()), (is_offered, raw.clone()));
        let conversation = host.only_conversation();
        let verbs = conversation.verbs();
        assert_eq!((verbs.contains(&"BDAT"), verbs.contains(&"DATA")), (is_offered, !is_offered));
    }
}
