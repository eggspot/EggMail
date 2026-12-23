use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_mime::MimeMessage;
use eggmail_server::mailboxes::sending::{MailSendError, MailSendRefusal, MailSent, OriginalMail, OutgoingMail};
use eggmail_server::mailboxes::sent_delivery::{SentDelivery, SentState};
use eggmail_server::runtime::Runtime;
use eggmail_server::submission::SubmissionRefusal;
use eggmail_storage::records::{
    Domain, IdempotencyKey, MailFlags, MailFolderRole, MailMessage, MailMessageKind, Mailbox, MailboxStatus,
    RecordedContent,
};

use crate::action_rig::eventually;
use crate::intake_rig::{RECEIVED, address};
use crate::mailbox_purge::mailbox_of;
use crate::runtime_rig::{RECIPIENT, World};
use crate::stores::{DAY, TestStore, only};

pub(crate) const ANNA: &str = "anna@example.org";
const SALES: &str = "sales@example.org";

pub(crate) struct SendingRig {
    pub(crate) world: World,
    pub(crate) runtime: Runtime,
    pub(crate) anna: Mailbox,
}

impl SendingRig {
    pub(crate) async fn start(store: TestStore) -> Self {
        Self::start_with(store, &[]).await
    }

    async fn start_with(store: TestStore, settings: &[(&str, &str)]) -> Self {
        let world = World::new(store).await.with_settings(settings);
        let anna = world.open_mailbox(&world.acme, ANNA, &[SALES]).await;
        let runtime = world.build().await;
        Self { world, runtime, anna }
    }

    pub(crate) async fn send(&self, mail: OutgoingMail) -> Result<MailSent, MailSendError> {
        self.runtime.mailbox_sender.send(mail).await
    }

    pub(crate) async fn send_to(&self, recipients: &[&str]) -> MailMessage {
        queued(self.send(outgoing(&self.world, &self.anna, &message_from(ANNA), recipients)).await)
    }

    async fn is_refused(&self, mail: OutgoingMail) -> MailSendRefusal {
        let sent_before = self.sent().await.len();
        let refusal = refusal_of(self.send(mail).await);
        assert_eq!(self.sent().await.len(), sent_before, "{refusal:?} leaves no copy");
        refusal
    }

    pub(crate) async fn sent(&self) -> Vec<MailMessage> {
        self.world.mail_in(&self.anna, MailFolderRole::Sent).await
    }
}

pub(crate) fn outgoing(world: &World, mailbox: &Mailbox, message: &str, recipients: &[&str]) -> OutgoingMail {
    OutgoingMail {
        tenant: world.acme.clone(),
        mailbox: mailbox.clone(),
        recipients: recipients.iter().map(|recipient| address(recipient)).collect(),
        message: Bytes::from(message.to_owned()),
        draft_id: None,
        original: None,
        received_header: RECEIVED.as_bytes().to_vec(),
        remote_address: None,
        authenticated: None,
        idempotency: None,
    }
}

pub(crate) fn message_from(from: &str) -> String {
    message_with(&format!("From: {from}\r\n"))
}

fn message_with(headers: &str) -> String {
    format!("{headers}To: {RECIPIENT}\r\nSubject: Hello\r\n\r\nHi there.\r\n")
}

#[track_caller]
pub(crate) fn queued(result: Result<MailSent, MailSendError>) -> MailMessage {
    match result {
        Ok(MailSent::Queued(message)) => *message,
        other => panic!("the message is not queued: {other:?}"),
    }
}

#[track_caller]
fn refusal_of(result: Result<MailSent, MailSendError>) -> MailSendRefusal {
    match result {
        Err(MailSendError::Refused(refusal)) => refusal,
        other => panic!("the message is not refused: {other:?}"),
    }
}

pub(crate) fn header_of(message: &str, name: &str) -> Option<String> {
    let parsed = MimeMessage::parse(message.as_bytes());
    parsed.headers().first_value_named(name).map(|value| value.into_owned())
}

on_both_stores! {
    async fn a_sent_message_is_queued_and_kept_in_the_sent_folder(store) {
        let rig = SendingRig::start(store).await;
        let message = message_with("From: Anna <anna@example.org>\r\nBcc: boss@dest.example\r\n");
        let recipients = [RECIPIENT, "boss@dest.example", RECIPIENT];
        let copy = queued(rig.send(outgoing(&rig.world, &rig.anna, &message, &recipients)).await);
        assert_eq!(only(rig.sent().await), copy);
        assert_eq!((copy.kind, copy.flags), (MailMessageKind::Sent, MailFlags::SEEN));
        assert_eq!(copy.subject.as_deref(), Some("Hello"));
        let delivery = SentDelivery::of_json(copy.delivery_json.as_deref());
        assert_eq!((delivery.state(), delivery.recipients.len()), (SentState::Sending, 2));

        let kept = rig.world.mail_text(&copy).await;
        let outbound_id = copy.outbound_message_id.expect("the copy knows its message");
        let sent = rig.world.queued_message(outbound_id).await;
        assert_eq!(header_of(&kept, "Bcc").as_deref(), Some("boss@dest.example"));
        assert_eq!(header_of(&sent, "Bcc"), None);
        assert!(sent.starts_with(RECEIVED) && !kept.contains("Received:"), "{kept}");
        for name in ["Message-ID", "Date"] {
            assert!(header_of(&kept, name).is_some(), "{name}");
            assert_eq!(header_of(&kept, name), header_of(&sent, name), "{name}");
        }

        let deliveries = rig.world.claim_deliveries().await;
        let mut queued_for: Vec<_> = deliveries.iter().map(|delivery| delivery.recipient.as_str()).collect();
        queued_for.sort_unstable();
        assert_eq!(queued_for, ["boss@dest.example", RECIPIENT]);
        assert!(deliveries.iter().all(|delivery| delivery.envelope_from.as_str() == ANNA));
    }

    async fn the_message_history_does_not_show_what_a_mailbox_wrote(store) {
        let rig = SendingRig::start(store).await;
        let outbound_id = rig.send_to(&[RECIPIENT]).await.outbound_message_id.expect("a message id");
        let detail = rig.world.history.message(rig.world.acme.id, outbound_id).await.expect("the history is readable");
        let detail = detail.expect("the message is in the history");
        assert_eq!(detail.summary.subject, None);
        assert!(matches!(detail.content, RecordedContent::NotRecorded), "{:?}", detail.content);
    }

    async fn a_mailbox_sends_only_from_its_own_addresses(store) {
        let rig = SendingRig::start(store).await;
        rig.world.open_mailbox(&rig.world.acme, "ben@example.org", &[]).await;
        for (headers, is_own) in [
            ("From: anna@example.org\r\n", true),
            ("From: \"Anna\" <ANNA@Example.ORG>\r\n", true),
            ("From: Sales <sales@example.org>\r\n", true),
            ("From: anna@example.org\r\nSender: sales@example.org\r\n", true),
            ("From: ben@example.org\r\n", false),
            ("From: anna+tag@example.org\r\n", false),
            ("From: anna@elsewhere.example\r\n", false),
            ("From: anna@example.org, ben@example.org\r\n", false),
            ("From: anna@example.org\r\nFrom: ben@example.org\r\n", false),
            ("From: anna@example.org\r\nSender: ben@example.org\r\n", false),
            ("From: nobody at all\r\n", false),
            ("", false),
        ] {
            let mail = outgoing(&rig.world, &rig.anna, &message_with(headers), &[RECIPIENT]);
            if is_own {
                queued(rig.send(mail).await);
            } else {
                assert_eq!(rig.is_refused(mail).await, MailSendRefusal::SenderIsNotTheMailbox, "{headers}");
            }
        }

        let own = rig.sent().await.len();
        assert_eq!((own, rig.world.claim_deliveries().await.len()), (4, 4));
    }

    async fn an_alias_is_the_sender_of_what_it_sends(store) {
        let rig = SendingRig::start(store).await;
        queued(rig.send(outgoing(&rig.world, &rig.anna, &message_from(SALES), &[RECIPIENT])).await);
        assert_eq!(only(rig.world.claim_deliveries().await).envelope_from.as_str(), SALES);
    }

    async fn a_mailbox_has_a_daily_number_of_recipients(store) {
        let rig = SendingRig::start_with(store, &[("Mail:DailySendLimit", "3")]).await;
        let to_two = || outgoing(&rig.world, &rig.anna, &message_from(ANNA), &["a@dest.example", "b@dest.example"]);
        queued(rig.send(to_two()).await);
        assert_eq!(rig.is_refused(to_two()).await, MailSendRefusal::DailyLimitReached { limit: 3 });
        rig.send_to(&["c@dest.example"]).await;
        rig.world.clock.advance(DAY);
        queued(rig.send(to_two()).await);

        let ben = Mailbox { daily_send_limit: Some(1), ..mailbox_of(&rig.world.acme, "ben@example.org") };
        let ben = rig.world.save_mailbox(ben, &[]).await;
        let mail = outgoing(&rig.world, &ben, &message_from("ben@example.org"), &["a@dest.example", "b@dest.example"]);
        assert_eq!(refusal_of(rig.send(mail).await), MailSendRefusal::DailyLimitReached { limit: 1 });
    }

    async fn a_limit_of_zero_means_the_mailbox_may_not_send(store) {
        let rig = SendingRig::start(store).await;
        let anna = rig.world.change_mailbox(&rig.anna, |anna| anna.daily_send_limit = Some(0)).await;
        let mail = outgoing(&rig.world, &anna, &message_from(ANNA), &[RECIPIENT]);
        assert_eq!(rig.is_refused(mail).await, MailSendRefusal::MailboxMayNotSend);
    }

    async fn a_refused_message_leaves_no_copy_and_does_not_count(store) {
        let rig = SendingRig::start_with(store, &[("Mail:DailySendLimit", "1")]).await;
        let domains = rig.world.config.domains(Some(rig.world.acme.id)).await.expect("the domains are readable");
        rig.world.save_domain(Domain { sending_paused: true, ..only(domains) }).await;
        let mail = outgoing(&rig.world, &rig.anna, &message_from(ANNA), &[RECIPIENT]);
        let refusal = rig.is_refused(mail).await;
        assert!(matches!(refusal, MailSendRefusal::Message(SubmissionRefusal::NotAllowed(_))), "{refusal:?}");
        let counted = rig.world.mail.try_count_send(rig.anna.id, 1, Some(1), rig.world.now()).await;
        assert!(counted.expect("the count is answered"));
    }

    async fn a_full_mailbox_sends_nothing(store) {
        let rig = SendingRig::start(store).await;
        let anna = rig.world.change_mailbox(&rig.anna, |anna| anna.quota_bytes = Some(10)).await;
        let mail = outgoing(&rig.world, &anna, &message_from(ANNA), &[RECIPIENT]);
        assert_eq!(rig.is_refused(mail).await, MailSendRefusal::MailboxFull);
        assert!(rig.world.claim_deliveries().await.is_empty());
    }

    async fn a_mailbox_of_a_full_tenant_sends_nothing(store) {
        let rig = SendingRig::start(store).await;
        let ben = rig.world.open_mailbox(&rig.world.acme, "ben@example.org", &[]).await;
        let received = rig.world.add_mail(&ben, MailFolderRole::Inbox, MailFlags::NONE, &message_from(RECIPIENT)).await;
        rig.world.limit_tenant(&rig.world.acme, received.size + 10).await;
        let mail = || outgoing(&rig.world, &rig.anna, &message_from(ANNA), &[RECIPIENT]);
        assert_eq!(rig.is_refused(mail()).await, MailSendRefusal::MailboxFull);
        rig.world.limit_tenant(&rig.world.acme, 100 * received.size).await;
        queued(rig.send(mail()).await);
    }

    async fn only_an_active_mailbox_sends(store) {
        let rig = SendingRig::start(store).await;
        let anna = rig.world.change_mailbox(&rig.anna, |anna| anna.status = MailboxStatus::Suspended).await;
        let mail = outgoing(&rig.world, &anna, &message_from(ANNA), &[RECIPIENT]);
        assert_eq!(rig.is_refused(mail).await, MailSendRefusal::MailboxNotActive);
    }

    async fn sending_a_draft_removes_it_and_marks_the_answered_message(store) {
        let rig = SendingRig::start(store).await;
        let (world, anna) = (&rig.world, &rig.anna);
        let received = world.add_mail(anna, MailFolderRole::Inbox, MailFlags::SEEN, &message_from(RECIPIENT)).await;
        let draft = world.add_mail(anna, MailFolderRole::Drafts, MailFlags::DRAFT, &message_from(ANNA)).await;
        let answer = |draft_id| OutgoingMail {
            draft_id: Some(draft_id),
            original: Some(OriginalMail { id: received.id, mark: MailFlags::ANSWERED }),
            ..outgoing(world, anna, &message_from(ANNA), &[RECIPIENT])
        };
        queued(rig.send(answer(draft.id)).await);
        assert!(world.mail_in(anna, MailFolderRole::Drafts).await.is_empty());
        let marked = only(world.mail_in(anna, MailFolderRole::Inbox).await);
        assert_eq!(marked.flags, MailFlags::SEEN | MailFlags::ANSWERED);

        queued(rig.send(answer(received.id)).await);
        assert_eq!(world.mail_in(anna, MailFolderRole::Inbox).await.len(), 1);
    }

    async fn a_repeated_request_sends_once(store) {
        let rig = SendingRig::start_with(store, &[("Mail:DailySendLimit", "2")]).await;
        let mail = OutgoingMail {
            idempotency: Some(IdempotencyKey {
                key: format!("mailbox:{}:first", ids::compact(rig.anna.id)),
                fingerprint: Some("print".to_owned()),
                lifetime: None,
            }),
            ..outgoing(&rig.world, &rig.anna, &message_from(ANNA), &[RECIPIENT])
        };
        let first = queued(rig.send(mail.clone()).await);
        let again = rig.send(mail).await.expect("the repetition is answered");
        let outbound_message_id = first.outbound_message_id.expect("a message id");
        let expected = MailSent::AlreadyQueued { outbound_message_id, fingerprint: Some("print".to_owned()) };
        assert_eq!(again, expected);
        assert_eq!((rig.sent().await.len(), rig.world.claim_deliveries().await.len()), (1, 1));
        rig.send_to(&[RECIPIENT]).await;
    }

    async fn a_caller_that_goes_away_does_not_stop_the_message(store) {
        let rig = SendingRig::start(store).await;
        let mail = outgoing(&rig.world, &rig.anna, &message_from(ANNA), &[RECIPIENT]);
        let sender = Arc::clone(&rig.runtime.mailbox_sender);
        let left = tokio::time::timeout(Duration::ZERO, sender.send(mail)).await;
        eventually("the message is queued", async || !rig.world.claim_deliveries().await.is_empty()).await;
        assert_eq!(rig.sent().await.len(), 1, "{left:?}");
    }
}
