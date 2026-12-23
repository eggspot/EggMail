use std::time::Duration;

use eggmail_core::ids;
use eggmail_server::mailboxes::sent_delivery::{SentDelivery, SentState};
use eggmail_server::mailboxes::sent_mail::UndeliveredNotice;
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{
    DeliveryAttempt, DeliveryOutcome, MailFlags, MailFolderRole, MailMessage, MailMessageKind, SentMailOutcome,
};

use crate::action_rig::eventually;
use crate::mailbox_sending::{ANNA, SendingRig, message_from, outgoing, queued};
use crate::runtime_rig::{RECIPIENT, World, no_such_user};
use crate::stores::{HOUR, MINUTE, only};

const REFUSED: &str = "refused@dest.example";
const LATER: &str = "later@dest.example";
const LEASE_NAME: &str = "sent-mail";

fn state_of(message: &MailMessage) -> SentState {
    SentDelivery::of_json(message.delivery_json.as_deref()).state()
}

fn notice_of(message: &MailMessage) -> UndeliveredNotice {
    let json = message.delivery_json.as_deref().expect("a notice says what it is about");
    serde_json::from_str(json).expect("the notice is readable")
}

impl SendingRig {
    async fn attempt_deliveries(&self) {
        for delivery in self.world.claim_deliveries().await {
            let recipient = delivery.recipient.as_str();
            let outcome = match recipient {
                REFUSED => DeliveryOutcome::Failed,
                LATER if delivery.attempt == 0 => {
                    DeliveryOutcome::Deferred { next_attempt_at: self.world.now() + HOUR }
                }
                _ => DeliveryOutcome::Delivered,
            };
            let refusal = (outcome == DeliveryOutcome::Failed).then(|| "No such user".to_owned());
            let attempt = DeliveryAttempt {
                smtp_code: Some(if refusal.is_some() { 550 } else { 250 }),
                enhanced_code: refusal.is_some().then(|| "5.1.1".to_owned()),
                message: refusal,
                mx_host: Some("mx.dest.example".to_owned()),
                ..DeliveryAttempt::new(delivery.delivery_id, outcome, self.world.now())
            };
            self.world.queue.record_attempt(attempt).await.expect("the attempt is recorded");
        }
    }

    async fn update(&self) -> usize {
        self.runtime.sent_mail.run_once().await.expect("the pass runs")
    }

    async fn waiting_outcomes(&self) -> Vec<SentMailOutcome> {
        self.world.queue.sent_mail_outcomes(100).await.expect("the outcomes are readable")
    }

    async fn notices(&self) -> Vec<MailMessage> {
        self.world.mail_in(&self.anna, MailFolderRole::Inbox).await
    }
}

on_both_stores! {
    async fn a_sent_message_shows_how_far_its_delivery_is(store) {
        let rig = SendingRig::start(store).await;
        rig.send_to(&[RECIPIENT, LATER]).await;
        assert_eq!(state_of(&only(rig.sent().await)), SentState::Sending);
        assert_eq!(rig.update().await, 1);
        assert_eq!(state_of(&only(rig.sent().await)), SentState::Queued);
        rig.attempt_deliveries().await;
        assert_eq!(rig.update().await, 2);
        assert_eq!(state_of(&only(rig.sent().await)), SentState::Delayed);
        rig.world.clock.advance(HOUR);
        rig.attempt_deliveries().await;
        assert_eq!(rig.update().await, 1);
        assert_eq!(state_of(&only(rig.sent().await)), SentState::Delivered);
        assert_eq!((rig.update().await, rig.notices().await.len()), (0, 0));
    }

    async fn a_failure_is_told_in_the_conversation_of_the_message(store) {
        let rig = SendingRig::start(store).await;
        let sent = rig.send_to(&[RECIPIENT, REFUSED]).await;
        rig.attempt_deliveries().await;
        rig.update().await;
        assert_eq!(state_of(&only(rig.sent().await)), SentState::PartlyDelivered);

        let notice = only(rig.notices().await);
        assert_eq!((notice.kind, notice.flags), (MailMessageKind::Notice, MailFlags::NONE));
        assert_eq!(notice.thread_id, sent.thread_id);
        assert_eq!(notice.in_reply_to, sent.message_id_header);
        let about = notice_of(&notice);
        assert_eq!((about.message_id, about.subject.as_deref()), (Some(ids::compact(sent.id)), Some("Hello")));
        let failed = only(about.recipients);
        assert_eq!((&*failed.address, &*failed.state), (REFUSED, "failed"));
        assert_eq!((failed.code, failed.status.as_deref()), (Some(550), Some("5.1.1")));
        assert_eq!(failed.reason.as_deref(), Some("No such user"));
        let text = rig.world.mail_text(&notice).await;
        assert!(text.contains("Final-Recipient: rfc822; refused@dest.example\r\n"), "{text}");
        assert!(!text.contains(&format!("Final-Recipient: rfc822; {RECIPIENT}")), "{text}");
    }

    async fn failures_seen_together_give_one_notice(store) {
        let rig = SendingRig::start(store).await;
        rig.send_to(&[RECIPIENT, LATER, REFUSED]).await;
        let deliveries = rig.world.claim_deliveries().await;
        for delivery in &deliveries {
            let failed = DeliveryAttempt::new(delivery.delivery_id, DeliveryOutcome::Failed, rig.world.now());
            rig.world.queue.record_attempt(failed).await.expect("the attempt is recorded");
        }

        rig.update().await;
        assert_eq!(state_of(&only(rig.sent().await)), SentState::Failed);
        assert_eq!(notice_of(&only(rig.notices().await)).recipients.len(), deliveries.len());
    }

    async fn an_interrupted_update_does_not_repeat_the_notice(store) {
        let rig = SendingRig::start(store).await;
        rig.send_to(&[REFUSED]).await;
        rig.attempt_deliveries().await;
        let outcomes = rig.waiting_outcomes().await;
        assert_eq!(rig.update().await, outcomes.len());
        for outcome in &outcomes {
            rig.world.queue.add_sent_mail_outcome(outcome).await.expect("the outcome is there again");
        }

        assert_eq!(rig.update().await, outcomes.len());
        assert_eq!(rig.notices().await.len(), 1);
    }

    async fn a_failure_is_told_even_without_the_sent_copy(store) {
        let rig = SendingRig::start(store).await;
        let sent = rig.send_to(&[REFUSED]).await;
        rig.world.mail.delete(rig.anna.id, &[sent.id], rig.world.now()).await.expect("the copy is deleted");
        rig.attempt_deliveries().await;
        rig.update().await;
        let about = notice_of(&only(rig.notices().await));
        assert_eq!((about.message_id, about.subject), (None, None));
        assert_eq!(only(about.recipients).address, REFUSED);
    }

    async fn a_deleted_mailbox_hears_nothing(store) {
        let rig = SendingRig::start(store).await;
        rig.send_to(&[REFUSED]).await;
        rig.attempt_deliveries().await;
        rig.world.config.delete_mailbox(rig.anna.id, rig.world.now()).await.expect("the mailbox is deleted");
        rig.update().await;
        assert!(rig.notices().await.is_empty() && rig.waiting_outcomes().await.is_empty());
    }

    async fn one_replica_updates_at_a_time(store) {
        let rig = SendingRig::start(store).await;
        rig.send_to(&[RECIPIENT]).await;
        let lease = Duration::from_mins(5);
        let held = rig.world.config.acquire_lease(LEASE_NAME, "another replica", lease, rig.world.now()).await;
        assert!(held.expect("the lease is answered").is_some());
        assert_eq!(rig.update().await, 0);
        assert_eq!(state_of(&only(rig.sent().await)), SentState::Sending);
        rig.world.clock.advance(lease + MINUTE);
        assert_eq!(rig.update().await, 1);
        assert!(rig.world.lease_is_free(LEASE_NAME).await);
    }

    async fn the_running_server_tells_a_mailbox_what_happened(store) {
        let world = World::new(store).await;
        let anna = world.open_mailbox(&world.acme, ANNA, &[]).await;
        let rig = world.start().await;
        let refuse = |recipient: &str| -> Option<Reply> { (recipient == REFUSED).then(no_such_user) };
        rig.internet.remote.answer_recipients(refuse);
        let mail = outgoing(&rig.world, &anna, &message_from(ANNA), &[RECIPIENT, REFUSED]);
        queued(rig.runtime.mailbox_sender.send(mail).await);
        let has_notice = async || !rig.mail_in(&anna, MailFolderRole::Inbox).await.is_empty();
        eventually("the mailbox gets a notice", has_notice).await;
        let is_settled = async || {
            state_of(&only(rig.mail_in(&anna, MailFolderRole::Sent).await)) == SentState::PartlyDelivered
        };
        eventually("the sent copy shows both results", is_settled).await;
        assert_eq!(rig.internet.deliveries().len(), 1);
        assert!(rig.internet.notices().is_empty());
        rig.stop().await;
    }
}
