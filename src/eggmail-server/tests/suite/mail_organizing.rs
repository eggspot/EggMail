use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{ids, timestamps};
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::mail_clock::MailClock;
use eggmail_storage::records::{MailFlags, MailFolderRole, MailMessage, MailMessageKind, MailboxPermission};
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::action_rig::eventually;
use crate::api_mail::{LAN, MailRig, has_reason, letter};
use crate::api_rig::{Answer, ApiServer, ApiSetup, items_of, texts_of};
use crate::stores::{DAY, HOUR, MINUTE, only};

impl MailRig {
    pub(crate) async fn clock_ticks(&self) -> usize {
        MailClock::new(Arc::clone(&self.server.api)).run_once().await.expect("the clock runs")
    }

    pub(crate) fn in_time(&self, wait: std::time::Duration) -> String {
        timestamps::iso_milliseconds(self.now() + wait)
    }

    async fn label(&self, name: &str) -> Answer {
        self.post("/labels", json!({ "name": name, "color": "teal" })).await.is_created()
    }

    async fn draft_for_later(&self, wait: std::time::Duration) -> String {
        let draft = json!({ "to": [LAN], "subject": "Later", "text": "Hello" });
        let id = self.post("/drafts", draft).await.is_created().id();
        let at = json!({ "sendAt": self.in_time(wait) });
        self.post(&format!("/drafts/{id}/schedule"), at).await.is_ok();
        id
    }
}

fn id_of(message: &MailMessage) -> String {
    ids::compact(message.id)
}

fn is_seen(message: &MailMessage) -> bool {
    message.flags.contains(MailFlags::SEEN)
}

on_both_stores! {
    async fn a_label_is_a_keyword_on_the_message(store) {
        let rig = MailRig::new(store).await;
        let label = rig.label("Khách hàng").await;
        let (name, keyword) = (label.string("name"), label.string("keyword").to_owned());
        assert_eq!((name, label.string("color")), ("Khách hàng", "teal"));
        assert!(keyword.is_ascii() && !keyword.contains(' '), "{keyword}");
        let message = rig.received(&letter("one", "first")).await;
        rig.received(&letter("two", "second")).await;
        let change = json!({ "messageIds": [id_of(&message)], "addLabelIds": [label.id()] });
        let changed = rig.post("/messages/update", change).await.is_ok();
        assert_eq!(items_of(&changed["changed"])[0]["keywords"], json!([keyword]));

        for query in [format!("label={}", label.id()), "label=Kh%C3%A1ch%20h%C3%A0ng".to_owned()] {
            let found = rig.get(&format!("/messages?{query}")).await.is_ok();
            assert_eq!(texts_of(found.items(), "subject"), ["one"], "{query}");
        }

        let path = format!("/labels/{}", label.id());
        let renamed = rig.anna.patch(&rig.path(&path), json!({ "name": "Clients", "color": "red" })).await.is_ok();
        assert_eq!((renamed.string("name"), renamed.string("keyword")), ("Clients", keyword.as_str()));
        let taken = rig.label("Other").await;
        let same_name = json!({ "name": "clients" });
        let refused = rig.anna.patch(&rig.path(&format!("/labels/{}", taken.id())), same_name).await;
        refused.is_problem(ErrorCode::Conflict);
        rig.post("/labels", json!({ "name": "x", "color": "plaid" })).await.is_problem(ErrorCode::ValidationFailed);
        rig.anna.delete(&rig.path(&path)).await.has_no_content();
        assert_eq!(texts_of(rig.get("/labels").await.is_ok().items(), "name"), ["Other"]);

        let remove = json!({ "messageIds": [id_of(&message)], "removeLabelIds": [taken.id()] });
        rig.post("/messages/update", remove).await.is_ok();
    }

    async fn templates_belong_to_the_mailbox(store) {
        let rig = MailRig::new(store).await;
        let made = json!({ "name": "Thanks", "subject": "Thank you", "html": "<p>Thanks!</p>" });
        let made = rig.post("/templates", made).await.is_created();
        let path = rig.path(&format!("/templates/{}", made.id()));
        let changed = json!({ "name": "Thanks", "subject": "Many thanks", "html": "<p>Thanks a lot!</p>" });
        assert_eq!(rig.anna.put(&path, changed).await.is_ok().string("subject"), "Many thanks");
        let colleague = rig.member("colleague", MailboxPermission::Send).await;
        let shared = colleague.get(&rig.path("/templates")).await.is_ok();
        assert_eq!(texts_of(shared.items(), "subject"), ["Many thanks"]);
        rig.anna.delete(&path).await.has_no_content();
        assert!(rig.get("/templates").await.is_ok().items().is_empty());
    }

    async fn snoozed_mail_comes_back_unread_and_on_top(store) {
        let rig = MailRig::new(store).await;
        let message = rig.received(&letter("Invoice", "pay")).await;
        rig.post("/messages/update", json!({ "messageIds": [id_of(&message)], "isSeen": true })).await.is_ok();
        let snooze = json!({ "messageIds": [id_of(&message)], "until": rig.in_time(HOUR) });
        rig.post("/messages/snooze", snooze).await.is_ok();
        assert!(rig.mail(MailFolderRole::Inbox).await.is_empty());
        assert_eq!(rig.mail(MailFolderRole::Snoozed).await.len(), 1);
        let timers = rig.get("/timers").await.is_ok();
        assert_eq!(timers.items()[0]["kind"], json!("snooze"));

        rig.pass(HOUR - MINUTE);
        assert_eq!(rig.clock_ticks().await, 0);
        rig.received(&letter("Newer", "news")).await;
        rig.pass(MINUTE);
        assert_eq!(rig.clock_ticks().await, 1);
        let inbox = rig.mail(MailFolderRole::Inbox).await;
        let back = inbox.iter().find(|mail| mail.id == message.id).expect("the message is back");
        assert!(!is_seen(back));
        assert!(inbox.iter().all(|mail| mail.received_at <= back.received_at), "{inbox:?}");
        assert!(rig.get("/timers").await.is_ok().items().is_empty());
        assert_eq!(rig.clock_ticks().await, 0);
    }

    async fn a_change_is_carried_out_whole_when_the_browser_leaves(store) {
        let rig = MailRig::new(store).await;
        let message = rig.received(&letter("Invoice", "pay")).await;
        let snooze = json!({ "messageIds": [id_of(&message)], "until": rig.in_time(HOUR) });
        let left = tokio::time::timeout(Duration::ZERO, rig.post("/messages/snooze", snooze)).await;
        assert!(left.is_err(), "the browser leaves before the answer: {left:?}");
        eventually("the message sleeps", async || rig.mail(MailFolderRole::Snoozed).await.len() == 1).await;
        assert_eq!(rig.get("/timers").await.is_ok().items().len(), 1);
    }

    async fn moving_snoozed_mail_ends_the_wait(store) {
        let rig = MailRig::new(store).await;
        let message = rig.received(&letter("Invoice", "pay")).await;
        let snooze = json!({ "messageIds": [id_of(&message)], "until": rig.in_time(HOUR) });
        rig.post("/messages/snooze", snooze).await.is_ok();
        let archive = rig.folder(MailFolderRole::Archive).await;
        let moved = json!({ "messageIds": [id_of(&message)], "moveToFolderId": archive });
        rig.post("/messages/update", moved).await.is_ok();
        rig.pass(HOUR);
        rig.clock_ticks().await;
        assert_eq!(rig.mail(MailFolderRole::Archive).await.len(), 1);
        assert!(rig.mail(MailFolderRole::Inbox).await.is_empty());
    }

    async fn a_scheduled_message_is_sent_at_its_time_once(store) {
        let rig = MailRig::new(store).await;
        let id = rig.draft_for_later(HOUR).await;
        assert_eq!(id_of(&only(rig.mail(MailFolderRole::Scheduled).await)), id);
        rig.pass(HOUR - MINUTE);
        rig.clock_ticks().await;
        assert!(rig.claim_deliveries().await.is_empty());
        rig.pass(MINUTE);
        assert_eq!(rig.clock_ticks().await, 1);
        assert_eq!(rig.clock_ticks().await, 0);
        assert_eq!(rig.claim_deliveries().await.len(), 1);
        assert!(rig.mail(MailFolderRole::Scheduled).await.is_empty());
        let sent = only(rig.mail(MailFolderRole::Sent).await);
        assert_eq!((sent.kind, sent.subject.as_deref()), (MailMessageKind::Sent, Some("Later")));
        let too_late = rig.anna.delete(&rig.path(&format!("/drafts/{id}/schedule"))).await;
        has_reason(too_late, ErrorCode::Conflict, "not_scheduled");
    }

    async fn two_replicas_send_a_scheduled_message_once(store) {
        let rig = MailRig::new(store).await;
        rig.draft_for_later(HOUR).await;
        let twin = ApiServer::start(&rig.store, ApiSetup::default());
        rig.pass(HOUR);
        let clocks = [Arc::clone(&rig.server.api), Arc::clone(&twin.api)].map(MailClock::new);
        let (one, other) = tokio::join!(clocks[0].run_once(), clocks[1].run_once());
        assert_eq!(one.expect("the clock runs") + other.expect("the clock runs"), 1);
        assert_eq!(rig.claim_deliveries().await.len(), 1);
        assert_eq!(rig.mail(MailFolderRole::Sent).await.len(), 1);
    }

    async fn a_scheduled_message_can_be_taken_back(store) {
        let rig = MailRig::new(store).await;
        let id = rig.draft_for_later(HOUR).await;
        rig.anna.delete(&rig.path(&format!("/drafts/{id}/schedule"))).await.has_no_content();
        assert_eq!(rig.mail(MailFolderRole::Drafts).await.len(), 1);
        rig.pass(2 * HOUR);
        rig.clock_ticks().await;
        assert!(rig.claim_deliveries().await.is_empty());
    }

    async fn a_message_that_cannot_go_out_comes_back_with_a_notice(store) {
        let rig = MailRig::new(store).await;
        rig.draft_for_later(HOUR).await;
        let anna = rig.user("anna").await;
        let reader = MailboxPermission::Read;
        rig.permit(&anna, &rig.mailbox, reader).await;
        rig.pass(HOUR);
        rig.clock_ticks().await;
        assert!(rig.claim_deliveries().await.is_empty());
        assert_eq!(rig.mail(MailFolderRole::Drafts).await.len(), 1);
        let notice = only(rig.mail(MailFolderRole::Inbox).await);
        assert_eq!(notice.kind, MailMessageKind::Notice);
        assert!(rig.mail_text(&notice).await.contains("Later"));
    }
}

on_sqlite_store! {
    async fn unusable_times_are_refused(store) {
        let rig = MailRig::new(store).await;
        let message = rig.received(&letter("one", "first")).await;
        for until in [rig.in_time(HOUR * 24 * 400), timestamps::iso_milliseconds(OffsetDateTime::UNIX_EPOCH), "soon".to_owned()] {
            let snooze = json!({ "messageIds": [id_of(&message)], "until": until });
            rig.post("/messages/snooze", snooze).await.is_invalid(&["until"]);
        }
        let draft = rig.post("/drafts", json!({ "to": ["nobody"], "text": "x" })).await.is_created().id();
        let at = json!({ "sendAt": rig.in_time(DAY) });
        rig.post(&format!("/drafts/{draft}/schedule"), at.clone()).await.is_problem(ErrorCode::ValidationFailed);
        let received = format!("/drafts/{}/schedule", id_of(&message));
        rig.post(&received, at).await.is_problem(ErrorCode::NotFound);
        let reader = rig.member("reader", MailboxPermission::Read).await;
        let snooze = json!({ "messageIds": [id_of(&message)], "until": rig.in_time(HOUR) });
        reader.post(&rig.path("/messages/snooze"), snooze).await.is_problem(ErrorCode::Forbidden);
        assert_eq!(rig.get("/timers").await.is_ok()["next_cursor"], Value::Null);
    }
}
