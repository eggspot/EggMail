use eggmail_core::ids;
use eggmail_storage::records::{
    AcceptedMessage, DeliveryAttempt, DeliveryOutcome, MailDestination, MailFolderRole, MessageSource, NewMailMessage,
    SentMailOutcome, SentMailState,
};
use uuid::Uuid;

use crate::harness::{HOUR, MINUTE, TENANT_A, TestStore, only};
use crate::mail::TestMailbox;

type Seen = (Option<String>, SentMailState);

async fn send(store: &TestStore, source: MessageSource, recipients: &[&str]) -> AcceptedMessage {
    store.accept(AcceptedMessage { source, ..store.message_to(recipients) }).await
}

async fn outcomes(store: &TestStore) -> Vec<SentMailOutcome> {
    store.queue.sent_mail_outcomes(100).await.expect("the outcomes are readable")
}

async fn take_outcomes(store: &TestStore) -> Vec<SentMailOutcome> {
    let taken = outcomes(store).await;
    let ids: Vec<Uuid> = taken.iter().map(|outcome| outcome.id).collect();
    store.queue.forget_sent_mail_outcomes(&ids).await.expect("the outcomes are removed");
    taken
}

async fn take_states(store: &TestStore) -> Vec<Seen> {
    take_outcomes(store).await.into_iter().map(|outcome| (outcome.recipient, outcome.state)).collect()
}

pub(crate) fn failed_outcome(store: &TestStore, recipient: &str) -> SentMailOutcome {
    SentMailOutcome {
        id: ids::new_id_at(store.now()),
        message_id: ids::new_id(),
        tenant_id: TENANT_A,
        sender: "anna@example.com".to_owned(),
        recipient: Some(recipient.to_owned()),
        state: SentMailState::Failed,
        smtp_code: Some(550),
        enhanced_code: Some("5.1.1".to_owned()),
        message: Some("No such user".to_owned()),
        mx_host: None,
        at: store.now(),
    }
}

fn to(recipient: &str, state: SentMailState) -> Seen {
    (Some(recipient.to_owned()), state)
}

on_every_store! {
    async fn only_mail_from_a_mailbox_leaves_outcomes(store) {
        for source in [MessageSource::Smtp, MessageSource::Api, MessageSource::System, MessageSource::Forward] {
            send(&store, source, &["a@example.org"]).await;
        }

        for delivery in store.claim().await {
            store.record(&delivery, DeliveryOutcome::Failed).await;
        }

        assert!(outcomes(&store).await.is_empty());
    }

    async fn an_accepted_message_is_reported_as_queued_with_its_sender(store) {
        let message = send(&store, MessageSource::Mailbox, &["a@example.org", "b@example.org"]).await;
        let queued = only(outcomes(&store).await);
        assert_eq!((queued.message_id, queued.tenant_id), (message.message_id, TENANT_A));
        assert_eq!((&*queued.sender, &queued.recipient), (message.envelope_from.as_str(), &None));
        assert_eq!((queued.state, queued.at), (SentMailState::Queued, message.received_at));
    }

    async fn every_final_result_leaves_one_outcome(store) {
        let cases = [
            (DeliveryOutcome::Delivered, SentMailState::Delivered),
            (DeliveryOutcome::Failed, SentMailState::Failed),
            (DeliveryOutcome::Expired, SentMailState::Expired),
            (DeliveryOutcome::Suppressed, SentMailState::Suppressed),
            (DeliveryOutcome::Cancelled, SentMailState::Cancelled),
        ];
        for (outcome, state) in cases {
            send(&store, MessageSource::Mailbox, &["a@example.org"]).await;
            take_outcomes(&store).await;
            let delivery = store.claim_one().await;
            store.record(&delivery, outcome).await;
            store.record(&delivery, outcome).await;
            assert_eq!(take_states(&store).await, [to("a@example.org", state)], "{outcome:?}");
        }
    }

    async fn an_outcome_carries_the_answer_of_the_other_server(store) {
        let message = send(&store, MessageSource::Mailbox, &["a@example.org"]).await;
        take_outcomes(&store).await;
        let delivery = store.claim_one().await;
        let refused = DeliveryAttempt {
            smtp_code: Some(550),
            enhanced_code: Some("5.1.1".to_owned()),
            message: Some("No such user".to_owned()),
            ..store.attempt(&delivery, DeliveryOutcome::Failed)
        };
        store.record_attempt(refused).await;
        let outcome = only(outcomes(&store).await);
        assert_eq!((outcome.message_id, &*outcome.sender), (message.message_id, message.envelope_from.as_str()));
        assert_eq!((outcome.smtp_code, outcome.enhanced_code.as_deref()), (Some(550), Some("5.1.1")));
        assert_eq!(outcome.message.as_deref(), Some("No such user"));
        assert_eq!((outcome.mx_host.as_deref(), outcome.at), (Some("mx.example.org"), store.now()));
    }

    async fn only_the_first_delay_is_reported(store) {
        send(&store, MessageSource::Mailbox, &["a@example.org"]).await;
        take_outcomes(&store).await;
        let held = store.claim_one().await;
        store.record(&held, DeliveryOutcome::Held { next_attempt_at: store.now() + MINUTE }).await;
        assert!(outcomes(&store).await.is_empty());

        store.clock.advance(MINUTE);
        for expected in [&[to("a@example.org", SentMailState::Deferred)][..], &[]] {
            let delivery = store.claim_one().await;
            store.defer(&delivery, store.now() + HOUR).await;
            assert_eq!(take_states(&store).await, expected);
            store.clock.advance(HOUR);
        }
    }

    async fn a_delivery_put_back_by_a_switch_is_not_reported(store) {
        send(&store, MessageSource::Mailbox, &["a@example.org"]).await;
        take_outcomes(&store).await;
        let delivery = store.claim_one().await;
        store.record(&delivery, DeliveryOutcome::AbortedBySwitch).await;
        assert!(outcomes(&store).await.is_empty());
    }

    async fn a_cancelled_message_reports_each_recipient(store) {
        let message = send(&store, MessageSource::Mailbox, &["a@example.org", "b@example.org"]).await;
        take_outcomes(&store).await;
        let cancelled = store.queue.cancel(TENANT_A, message.message_id, None, store.now(), None).await;
        assert_eq!(cancelled.expect("the message is cancelled").cancelled.len(), 2);
        let mut states = take_states(&store).await;
        states.sort();
        let expected = ["a@example.org", "b@example.org"].map(|recipient| to(recipient, SentMailState::Cancelled));
        assert_eq!(states, expected);
    }

    async fn outcomes_are_read_oldest_first_and_stay_until_they_are_forgotten(store) {
        let mut added = Vec::new();
        for recipient in ["a@example.org", "b@example.org", "c@example.org"] {
            store.clock.advance(MINUTE);
            let outcome = failed_outcome(&store, recipient);
            store.queue.add_sent_mail_outcome(&outcome).await.expect("the outcome is saved");
            added.push(outcome);
        }

        assert_eq!(store.queue.sent_mail_outcomes(2).await.expect("readable"), added[..2]);
        store.queue.forget_sent_mail_outcomes(&[added[0].id, added[1].id]).await.expect("they are removed");
        store.queue.forget_sent_mail_outcomes(&[]).await.expect("nothing is removed");
        assert_eq!(outcomes(&store).await, added[2..]);
    }

    async fn a_sent_copy_is_found_by_the_message_it_was_queued_as(store) {
        let mailbox = TestMailbox::create(&store).await;
        let outbound_id = ids::new_id();
        let sent = NewMailMessage {
            destination: MailDestination::Role(MailFolderRole::Sent),
            outbound_message_id: Some(outbound_id),
            ..mailbox.message("Hello")
        };
        let copy = mailbox.add(sent).await;
        for (id, expected) in [(outbound_id, Some(mailbox.id)), (ids::new_id(), None)] {
            assert_eq!(store.mail.mailbox_of_sent(id).await.expect("readable"), expected);
        }

        for (mailbox_id, id, expected) in [
            (mailbox.id, outbound_id, Some(copy.id)),
            (mailbox.id, ids::new_id(), None),
            (ids::new_id(), outbound_id, None),
        ] {
            let sent = store.mail.sent_message(mailbox_id, id).await.expect("the mailbox is readable");
            assert_eq!(sent.map(|sent| sent.id), expected);
        }
    }
}
