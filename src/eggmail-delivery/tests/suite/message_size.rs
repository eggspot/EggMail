use eggmail_storage::records::MessageEventType;
use eggmail_testkit::{FakeMailHost, HostAnswer, HostBehaviour, Moment};

use crate::lab::{Lab, LabOptions};
use crate::rig::{MESSAGE, Mail, RECIPIENT};

const SMALL: usize = 500;
const LARGE: usize = 5_000;

fn mail_of(body_length: usize) -> Mail {
    let line = format!("{}\r\n", "x".repeat(70));
    Mail::with_text(&format!("{MESSAGE}{}", line.repeat(body_length / line.len() + 1)), &[RECIPIENT])
}

async fn lab_with(behaviour: HostBehaviour) -> (Lab, FakeMailHost) {
    Lab::with_host(LabOptions::default(), behaviour).await
}

#[tokio::test]
async fn a_message_over_the_announced_size_never_leaves_and_does_not_harm_the_recipient() {
    let (lab, host) = lab_with(HostBehaviour::default().offering("SIZE 2000")).await;
    let bounced = lab.bounce(mail_of(LARGE)).await;
    assert_eq!((bounced.smtp_code, bounced.enhanced_code.as_deref()), (Some(552), Some("5.3.4")));
    assert!(!host.only_conversation().verbs().contains(&"MAIL"));
    assert!(!lab.rig.is_suppressed(RECIPIENT).await);
}

#[tokio::test]
async fn a_message_within_the_announced_size_declares_its_own() {
    let (lab, host) = lab_with(HostBehaviour::default().offering("SIZE 20000")).await;
    let mail = mail_of(LARGE);
    let declared = format!("SIZE={}", mail.raw.len());
    let message_id = lab.rig.send(mail).await;
    lab.rig.event(message_id, MessageEventType::Delivered).await;
    assert!(host.only_message().parameters.contains(&declared), "{declared}");
}

#[tokio::test]
async fn a_size_limit_the_host_only_enforces_is_a_permanent_failure_wherever_it_answers() {
    for behaviour in [HostBehaviour::default().without("SIZE"), HostBehaviour::default().offering("SIZE 0")] {
        let (lab, host) = lab_with(HostBehaviour { size_limit: Some(3_000), ..behaviour }).await;
        let bounced = lab.bounce(mail_of(LARGE)).await;
        assert_eq!(bounced.smtp_code, Some(552));
        assert!(host.messages().is_empty() && !lab.rig.is_suppressed(RECIPIENT).await);

        let message_id = lab.rig.send(mail_of(SMALL)).await;
        lab.rig.event(message_id, MessageEventType::Delivered).await;
        assert_eq!((host.messages().len(), host.connection_count()), (1, 1));
    }
}

#[tokio::test]
async fn a_full_mailbox_is_tried_again_and_reached_when_there_is_room() {
    let (lab, host) = Lab::with_default_host().await;
    host.answer_with(|moment| {
        matches!(moment, Moment::Recipient(_)).then(|| HostAnswer::reply("452 4.2.2 Mailbox full"))
    });
    let (message_id, _) = lab.defer(RECIPIENT).await;
    host.answer_normally();
    lab.retry_and_deliver(message_id).await;
    assert_eq!(host.messages().len(), 1);
    assert!(!lab.rig.is_suppressed(RECIPIENT).await);
}
