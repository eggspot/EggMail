use eggmail_storage::records::{MailFolderRole, MailMessageKind, MailboxPermission};

use crate::intake_rig::{say, send};
use crate::mail_app_reading::FAILURES_BEFORE_A_LOCK;
use crate::mail_app_rig::{ANNA, MailAppRig, SALES};
use crate::mailbox_sending::header_of;
use crate::runtime_rig::{RECIPIENT, SENDER, SUBMITTER, SUBMITTER_PASSWORD};
use crate::stores::{START, only};

const STRANGE: &str = "ben@example.org";

fn message_from(sender: &str) -> String {
    format!(
        "From: {sender}\r\nTo: {RECIPIENT}\r\nSubject: Offer\r\nMessage-ID: <offer@phone.example>\r\n\
         Date: Mon, 12 Oct 2026 12:30:00 +0000\r\n\r\nOur offer.\r\n"
    )
}

on_both_stores! {
    async fn a_mail_app_sends_as_its_mailbox(store) {
        let rig = MailAppRig::start(store).await;
        let mut client = rig.submitting().await;
        for sender in [ANNA, SALES] {
            let reply = send(&mut client, sender, &[RECIPIENT], &message_from(sender)).await;
            assert_eq!(reply.code(), 250, "{sender}: {reply}");
            rig.settle().await;
        }

        let delivered = rig.internet.deliveries();
        let senders: Vec<_> = delivered.iter().map(|message| header_of(&message.text(), "From")).collect();
        assert_eq!(senders, [Some(ANNA.to_owned()), Some(SALES.to_owned())]);
        assert!(delivered.iter().all(|message| message.recipients == [RECIPIENT]));
        let sent = rig.mail(MailFolderRole::Sent).await;
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|copy| copy.kind == MailMessageKind::Sent && copy.outbound_message_id.is_some()));
    }

    async fn the_copy_an_app_saves_itself_is_not_kept_twice(store) {
        let rig = MailAppRig::start(store).await;
        let message = message_from(ANNA);
        let mut client = rig.submitting().await;
        let reply = send(&mut client, ANNA, &[RECIPIENT], &message).await;
        assert_eq!(reply.code(), 250, "{reply}");
        let kept = only(rig.mail(MailFolderRole::Sent).await);

        let mut app = rig.open_app().await;
        let saved = app.append("Sent", "(\\Seen) ", &message).await;
        assert!(saved.is_ok() && saved.status.contains(&format!(" {}]", kept.uid)), "{saved:?}");
        assert_eq!(only(rig.mail(MailFolderRole::Sent).await).id, kept.id);
    }

    async fn a_mail_app_sends_from_no_other_address(store) {
        let rig = MailAppRig::start(store).await;
        let ben = rig.open_mailbox(&rig.acme, STRANGE, &[]).await;
        let mut client = rig.submitting().await;
        for sender in [STRANGE, SENDER, "anna@elsewhere.example"] {
            let reply = say(&mut client, &format!("MAIL FROM:<{sender}>")).await;
            assert!(reply.to_string().starts_with("550 5.7.1"), "{sender}: {reply}");
        }

        let reply = send(&mut client, ANNA, &[RECIPIENT], &message_from(STRANGE)).await;
        assert!(reply.to_string().starts_with("550 5.7.1"), "{reply}");
        assert!(rig.mail(MailFolderRole::Sent).await.is_empty());
        assert!(rig.mail_in(&ben, MailFolderRole::Sent).await.is_empty());
        rig.settle().await;
        assert!(rig.internet.deliveries().is_empty());
    }

    async fn a_member_who_may_only_read_sends_nothing(store) {
        let rig = MailAppRig::start(store).await;
        let password = rig.password_of_member("reader", MailboxPermission::Read).await;
        let (mut client, signed_in) = rig.try_to_submit_as(ANNA, &password).await;
        assert_eq!(signed_in.code(), 235, "{signed_in}");
        let reply = say(&mut client, &format!("MAIL FROM:<{ANNA}>")).await;
        assert!(reply.to_string().starts_with("550 5.7.1"), "{reply}");
    }

    async fn the_daily_limit_of_a_mailbox_holds_for_its_apps(store) {
        let rig = MailAppRig::start_with(store, &[("Mail:DailySendLimit", "1")]).await;
        let mut client = rig.submitting().await;
        let reply = send(&mut client, ANNA, &[RECIPIENT], &message_from(ANNA)).await;
        assert_eq!(reply.code(), 250, "{reply}");
        let reply = send(&mut client, ANNA, &[RECIPIENT], &message_from(ANNA)).await;
        assert!(reply.to_string().starts_with("450 4.7.1"), "{reply}");
        assert_eq!(rig.mail(MailFolderRole::Sent).await.len(), 1);
    }

    async fn a_deleted_app_password_sends_nothing_more(store) {
        let rig = MailAppRig::start(store).await;
        let mut client = rig.submitting().await;
        rig.revoke_app_passwords("anna").await;
        let reply = say(&mut client, &format!("MAIL FROM:<{ANNA}>")).await;
        assert_eq!(reply.code(), 530, "{reply}");
        let (_client, reply) = rig.try_to_submit_as(ANNA, &rig.password).await;
        assert_eq!(reply.code(), 535, "{reply}");
    }

    async fn credentials_named_like_a_mailbox_lock_nobody_out_of_it(store) {
        let rig = MailAppRig::start(store).await;
        let globex = rig.add_tenant("Globex", START, true).await;
        rig.add_smtp_credential(&globex, ANNA, SUBMITTER_PASSWORD).await;
        for attempt in 0..FAILURES_BEFORE_A_LOCK {
            let (_client, reply) = rig.try_to_submit_as(ANNA, &format!("guess-{attempt}")).await;
            assert_eq!(reply.code(), 535, "{reply}");
        }

        let (_client, reply) = rig.try_to_submit_as(ANNA, SUBMITTER_PASSWORD).await;
        assert_eq!(reply.code(), 454, "{reply}");
        let mut client = rig.submitting().await;
        let reply = send(&mut client, ANNA, &[RECIPIENT], &message_from(ANNA)).await;
        assert_eq!(reply.code(), 250, "{reply}");
    }

    async fn credentials_of_a_program_still_send_for_the_whole_tenant(store) {
        let rig = MailAppRig::start(store).await;
        let (mut client, signed_in) = rig.try_to_submit_as(SUBMITTER, SUBMITTER_PASSWORD).await;
        assert_eq!(signed_in.code(), 235, "{signed_in}");
        let reply = send(&mut client, SENDER, &[RECIPIENT], &message_from(SENDER)).await;
        assert_eq!(reply.code(), 250, "{reply}");
        let (_client, reply) = rig.try_to_submit_as(SUBMITTER, &rig.password).await;
        assert_eq!(reply.code(), 535, "{reply}");
        assert!(rig.mail(MailFolderRole::Sent).await.is_empty());
    }
}
