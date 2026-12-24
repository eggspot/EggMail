use std::time::Duration;

use eggmail_smtp_client::ClientOptions;
use eggmail_storage::records::MessageEventType;
use eggmail_testkit::{HostAnswer, HostBehaviour, Moment};

use crate::lab::{Lab, LabOptions};
use crate::rig::RECIPIENT;

const PATIENCE: Duration = Duration::from_secs(1);

fn waits_a_second_for(set: fn(&mut ClientOptions)) -> LabOptions {
    let mut client = ClientOptions::default();
    set(&mut client);
    LabOptions::with_client(client)
}

#[tokio::test]
async fn a_host_that_never_greets_loses_the_message_to_the_next_one() {
    let lab = Lab::start(waits_a_second_for(|client| client.greeting_timeout = PATIENCE)).await;
    let silent = lab.add_host("a.multi.example", HostBehaviour::default()).await;
    let second = lab.add_host("b.multi.example", HostBehaviour::default()).await;
    lab.rig.dns.mx("multi.example", 10, "a.multi.example").mx("multi.example", 20, "b.multi.example");
    silent.answer_with(|moment| (moment == Moment::Greeting).then(HostAnswer::silence));
    let delivered = lab.deliver("rcpt@multi.example").await;
    assert_eq!(delivered.mx_host.as_deref(), Some("b.multi.example"));
    assert_eq!((silent.connection_count(), second.messages().len()), (1, 1));
}

#[tokio::test]
async fn a_greeting_that_arrives_byte_by_byte_is_read_to_its_end() {
    let (lab, host) = Lab::with_default_host().await;
    host.answer_with(|moment| {
        let greeting = "220-mx.dest.example welcome\r\n220 ESMTP Postfix, patience please\r\n";
        (moment == Moment::Greeting).then(|| HostAnswer::trickled(greeting))
    });
    lab.deliver(RECIPIENT).await;
    assert_eq!(host.messages().len(), 1);
}

type Patience = fn(&mut ClientOptions);
type Silence = fn(Moment<'_>) -> Option<HostAnswer>;

#[tokio::test]
async fn a_host_that_falls_silent_before_the_message_was_sent_only_delays_it() {
    let silences: [(Patience, Silence); 3] = [
        (
            |client| client.greeting_timeout = PATIENCE,
            |moment| {
                let endless = || HostAnswer::raw("220-we are very slow today\r\n").then(HostAnswer::silence());
                (moment == Moment::Greeting).then(endless)
            },
        ),
        (
            |client| client.command_timeout = PATIENCE,
            |moment| matches!(moment, Moment::Recipient("b@dest.example")).then(HostAnswer::silence),
        ),
        (|client| client.data_start_timeout = PATIENCE, |moment| (moment == Moment::Data).then(HostAnswer::silence)),
    ];
    for (patience, silence) in silences {
        let behaviour = HostBehaviour::default().without("PIPELINING");
        let (lab, host) = Lab::with_host(waits_a_second_for(patience), behaviour).await;
        host.answer_with(silence);
        let message_id = lab.rig.send_to(&["a@dest.example", "b@dest.example"]).await;
        lab.settle().await;
        lab.rig.wait_for(message_id, MessageEventType::Deferred, 2).await;
        assert!(host.messages().is_empty() && !lab.may_have_arrived_twice(message_id).await);
        host.answer_normally();
        lab.retry(message_id).await;
        lab.rig.wait_for(message_id, MessageEventType::Delivered, 2).await;
        assert_eq!(host.only_message().recipients.len(), 2);
    }
}

#[tokio::test]
async fn a_verdict_that_never_arrives_marks_every_later_event_as_a_possible_duplicate() {
    for lose_verdict in [HostAnswer::silence, HostAnswer::close, HostAnswer::reset] {
        let options = waits_a_second_for(|client| client.end_of_data_timeout = PATIENCE);
        let (lab, host) = Lab::with_host(options, HostBehaviour::default()).await;
        lab.subscribe_to_everything().await;
        host.answer_with(move |moment| (moment == Moment::EndOfData).then(|| lose_verdict().keeping_the_message()));
        let (message_id, _) = lab.defer(RECIPIENT).await;
        assert!(lab.may_have_arrived_twice(message_id).await);
        assert_eq!(host.messages().len(), 1);

        host.answer_with(|moment| {
            (moment == Moment::EndOfData).then(|| HostAnswer::reply("450 4.7.1 Error: too much mail"))
        });
        lab.retry(message_id).await;
        let second_wait = lab.retry_wait(message_id, 2).await;
        host.answer_normally();
        lab.advance(second_wait);
        lab.rig.event(message_id, MessageEventType::Delivered).await;
        assert_eq!(host.messages().len(), 2);
        let payloads = lab.queued_payloads().await;
        let is_flagged = |payload: &String| payload.contains(r#""possible_duplicate":true"#);
        assert_eq!(payloads.len(), 3, "{payloads:?}");
        assert!(payloads.iter().all(is_flagged), "{payloads:?}");
    }
}

#[tokio::test]
async fn a_refusal_is_never_taken_for_a_lost_verdict() {
    let refusals = [
        (Moment::Data, "421 4.4.2 Timeout waiting for data, closing"),
        (Moment::EndOfData, "421 4.3.2 System going down, message not accepted"),
    ];
    for (refused_at, reply) in refusals {
        let (lab, host) = Lab::with_default_host().await;
        host.answer_with(move |moment| {
            (moment == refused_at).then(|| HostAnswer::reply(reply).then(HostAnswer::close()))
        });
        let (message_id, deferred) = lab.defer(RECIPIENT).await;
        assert_eq!(deferred.smtp_code, Some(421));
        host.answer_normally();
        lab.retry_and_deliver(message_id).await;
        assert!(!lab.may_have_arrived_twice(message_id).await, "{reply}");
        assert_eq!(host.messages().len(), 1, "{reply}");
    }
}
