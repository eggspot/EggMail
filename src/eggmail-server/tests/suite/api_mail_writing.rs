use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{MailFlags, MailFolderRole, MailMessage, MailboxMember, MailboxPermission};
use eggmail_testkit::{LoopbackHttp, http_response};
use http::Method;
use serde_json::{Value, json};

use crate::action_rig::eventually;
use crate::api_mail::{HELLO, LAN, MailRig, has_reason, letter};
use crate::api_rig::{Answer, items_of, texts_of, with_settings};
use crate::mailbox_sending::header_of;
use crate::stores::{DAY, HOUR, only};

const BAO: &str = "bao@customer.example";

fn id_of(message: &MailMessage) -> String {
    ids::compact(message.id)
}

fn written(members: Value) -> Value {
    let mut message = json!({ "to": [LAN], "subject": "Offer", "text": "Two boxes" });
    let Value::Object(members) = members else {
        panic!("{members} is not an object");
    };
    message.as_object_mut().expect("a message is an object").extend(members);
    message
}

impl MailRig {
    async fn upload(&self, name: &str, content: &'static str) -> String {
        let path = self.path(&format!("/uploads?fileName={name}"));
        let body = Bytes::from_static(content.as_bytes());
        self.anna.send(Method::POST, &path, Some("text/csv"), body).await.is_created().id()
    }

    async fn shown(&self, id: &str) -> Answer {
        self.get(&format!("/messages/{id}")).await.is_ok()
    }

    async fn save_again(&self, id: &str, body: Value) -> Answer {
        self.anna.put(&self.path(&format!("/drafts/{id}")), body).await
    }

    async fn sent_with(&self, members: Value) -> MailMessage {
        let answer = self.post("/send", written(members)).await.is_accepted();
        let sent = self.mail(MailFolderRole::Sent).await;
        sent.into_iter().find(|message| id_of(message) == answer.string("id")).expect("a copy is kept")
    }

    async fn queued_text(&self, sent: &MailMessage) -> String {
        self.queued_message(sent.outbound_message_id.expect("the copy knows the queued message")).await
    }

    async fn is_not_sent(&self, members: Value) -> Answer {
        let answer = self.post("/send", written(members)).await;
        assert!(self.mail(MailFolderRole::Sent).await.is_empty(), "a refused message leaves no copy");
        assert!(self.claim_deliveries().await.is_empty(), "a refused message is not queued");
        answer
    }
}

on_both_stores! {
    async fn a_draft_is_kept_as_it_was_typed(store) {
        let rig = MailRig::new(store).await;
        let upload = rig.upload("prices.csv", "a;1").await;
        let typed = json!({
            "to": ["Lan Anh <lan@cust", BAO],
            "bcc": [HELLO],
            "subject": "Báo giá",
            "html": "<p>Hello <b>Lan</b></p>",
            "attachments": [{ "uploadId": upload }],
        });
        let saved = rig.post("/drafts", typed).await.is_created();
        assert_eq!(saved.header("Location"), Some(rig.path(&format!("/messages/{}", saved.id())).as_str()));
        assert_eq!((&saved["isDraft"], &saved["kind"]), (&json!(true), &json!("draft")));
        assert_eq!(saved["folderId"], rig.folder(MailFolderRole::Drafts).await);
        let shown = rig.shown(&saved.id()).await;
        let expected = json!({ "to": ["Lan Anh <lan@cust", BAO], "cc": [], "bcc": [HELLO], "original": null });
        assert_eq!(shown["draft"], expected);
        assert_eq!(texts_of(items_of(&shown["to"]), "address"), [BAO], "only finished recipients are addresses");
        assert_eq!((shown.string("subject"), shown.string("text").trim()), ("Báo giá", "Hello Lan"));
        assert_eq!(shown["attachments"], saved["attachments"]);

        let attachment = &items_of(&saved["attachments"])[0];
        assert_eq!((&attachment["fileName"], &attachment["size"]), (&json!("prices.csv"), &json!(3)));
        let kept = json!([{ "messageId": saved.id(), "section": attachment["section"] }]);
        let again = rig.save_again(&saved.id(), json!({ "text": "Shorter", "attachments": kept })).await.is_ok();
        assert_ne!(again.id(), saved.id());
        assert_eq!(items_of(&again["attachments"])[0]["fileName"], "prices.csv");
        assert_eq!(id_of(&only(rig.mail(MailFolderRole::Drafts).await)), again.id());
        rig.save_again(&saved.id(), json!({})).await.is_problem(ErrorCode::NotFound);
        rig.save_again(&again.id(), json!({})).await.is_ok();
    }

    async fn only_drafts_can_be_saved_again(store) {
        let rig = MailRig::new(store).await;
        let received = rig.received(&letter("one", "first")).await;
        for id in [id_of(&received), ids::compact(ids::new_id())] {
            rig.save_again(&id, json!({ "text": "x" })).await.is_problem(ErrorCode::NotFound);
        }

        let with_draft = json!({ "draftId": id_of(&received) });
        rig.post("/drafts", with_draft).await.is_invalid(&["draftId"]);
        rig.post("/drafts", json!({ "to": ["x".repeat(70_000)] })).await.is_invalid(&["to"]);
        rig.post("/drafts", json!({ "colour": "blue" })).await.is_problem(ErrorCode::ValidationFailed);
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 1);
        rig.change_mailbox(&rig.mailbox, |mailbox| mailbox.quota_bytes = Some(100)).await;
        has_reason(rig.post("/drafts", json!({ "text": "x" })).await, ErrorCode::Conflict, "mailbox_full");
    }

    async fn a_message_is_sent_and_its_draft_goes(store) {
        let rig = MailRig::new(store).await;
        let draft = rig.post("/drafts", json!({ "text": "not finished" })).await.is_created();
        let upload = rig.upload("prices.csv", "a;1").await;
        let message = json!({
            "to": [format!("Lan Anh <{LAN}>"), LAN],
            "cc": [BAO],
            "bcc": ["boss@customer.example"],
            "subject": "Offer",
            "html": "<p>Two boxes</p>",
            "attachments": [{ "uploadId": upload }],
            "draftId": draft.id(),
        });
        let answer = rig.post("/send", message).await.is_accepted();
        let sent = only(rig.mail(MailFolderRole::Sent).await);
        let expected =
            json!({ "id": id_of(&sent), "threadId": ids::compact(sent.thread_id), "status": "queued" });
        assert_eq!(answer.json, expected);
        assert!(rig.mail(MailFolderRole::Drafts).await.is_empty());
        assert_eq!(rig.server.delivery_wakes.count(), 1);

        let (copy, queued) = (rig.mail_text(&sent).await, rig.queued_text(&sent).await);
        assert_eq!(header_of(&copy, "Bcc").as_deref(), Some("boss@customer.example"));
        assert_eq!(header_of(&queued, "Bcc"), None);
        assert!(!copy.contains("X-EggMail-Draft") && queued.contains("prices.csv"));
        let deliveries = rig.claim_deliveries().await;
        let mut recipients: Vec<_> = deliveries.iter().map(|claimed| claimed.recipient.as_str()).collect();
        recipients.sort_unstable();
        assert_eq!(recipients, [BAO, "boss@customer.example", LAN]);

        let shown = rig.shown(&id_of(&sent)).await;
        assert_eq!(shown["delivery"]["state"], "sending");
        assert_eq!(items_of(&shown["delivery"]["recipients"]).len(), 3);
        rig.clock.advance(HOUR / 2);
        let shown = rig.shown(&id_of(&sent)).await;
        assert_eq!(shown["deliveryState"], "failed", "nothing was heard of the message for too long");
    }

    async fn an_answer_joins_the_conversation_it_belongs_to(store) {
        let rig = MailRig::new(store).await;
        let received = rig.received(&letter("Order", "Two boxes please")).await;
        let answer = json!({ "original": { "id": id_of(&received), "action": "reply" } });
        let answer = rig.sent_with(answer).await;
        assert_eq!(answer.thread_id, received.thread_id);
        let text = rig.queued_text(&answer).await;
        assert_eq!(header_of(&text, "In-Reply-To").as_deref(), Some("<Order@x>"));
        assert_eq!(header_of(&text, "References").as_deref(), Some("<Order@x>"));
        assert_eq!(rig.shown(&id_of(&received)).await["isAnswered"], true);

        let original = json!({ "id": id_of(&answer), "action": "forward" });
        let parts = json!([{ "messageId": id_of(&received), "section": "1" }]);
        let passed_on = rig.sent_with(json!({ "to": [BAO], "original": original, "attachments": parts })).await;
        let text = rig.queued_text(&passed_on).await;
        let own_id = answer.message_id_header.as_deref().expect("a sent message has an id");
        assert_eq!(header_of(&text, "In-Reply-To"), None);
        let references = header_of(&text, "References").expect("the conversation is named");
        assert!(references.starts_with("<Order@x>") && references.ends_with(own_id), "{references}");
        assert_eq!(rig.shown(&id_of(&answer)).await["isForwarded"], true);

        let gone = json!({ "original": { "id": ids::compact(ids::new_id()), "action": "reply" } });
        let alone = rig.sent_with(gone).await;
        assert_eq!(header_of(&rig.queued_text(&alone).await, "References"), None);
    }

    async fn a_draft_remembers_what_it_answers(store) {
        let rig = MailRig::new(store).await;
        let received = rig.received(&letter("Order", "Two boxes please")).await;
        let original = json!({ "id": id_of(&received), "action": "reply" });
        let draft = rig.post("/drafts", json!({ "original": original })).await.is_created();
        assert_eq!(draft["threadId"], ids::compact(received.thread_id));
        assert_eq!(rig.shown(&draft.id()).await["draft"]["original"], original);
        assert_eq!(rig.shown(&id_of(&received)).await["isAnswered"], false);
    }

    async fn a_retry_with_the_same_key_sends_once(store) {
        let rig = MailRig::new(store).await;
        let anna = rig.anna.clone().with("Idempotency-Key", "offer-1");
        let upload = rig.upload("prices.csv", "a;1").await;
        let message = written(json!({ "attachments": [{ "uploadId": upload }] }));
        let path = rig.path("/send");
        let first = anna.post(&path, message.clone()).await.is_accepted();
        assert_eq!(first.header("Idempotent-Replayed"), None);
        rig.anna.delete(&rig.path(&format!("/uploads/{upload}"))).await.has_no_content();
        let retried = anna.post(&path, message).await.is_accepted();
        assert_eq!(retried.header("Idempotent-Replayed"), Some("true"));
        assert_eq!(retried.json, first.json);
        anna.post(&path, written(json!({}))).await.is_problem(ErrorCode::IdempotencyConflict);
        assert_eq!(id_of(&only(rig.mail(MailFolderRole::Sent).await)), first.id());

        let hers = rig.open_mailbox(&rig.acme, "sales@example.com", &[]).await;
        let other = MailRig { mailbox: hers, ..rig };
        let member = MailboxMember {
            mailbox_id: other.mailbox.id,
            user_id: other.user("anna").await.id,
            permission: MailboxPermission::Send,
            created_at: other.now(),
        };
        other.config.set_mailbox_member(&member).await.expect("the member is saved");
        let second = anna.post(&other.path("/send"), written(json!({}))).await.is_accepted();
        assert_ne!(second.id(), first.id(), "a key belongs to one mailbox");
    }

    async fn a_message_that_cannot_be_sent_is_refused_with_the_field_to_mend(store) {
        let rig = MailRig::new(store).await;
        let received = id_of(&rig.received(&letter("Order", "Two boxes")).await);
        let upload = rig.upload("prices.csv", "a;1").await;
        let unknown = ids::compact(ids::new_id());
        for (members, field) in [
            (json!({ "from": "somebody@example.com" }), "from"),
            (json!({ "from": LAN }), "from"),
            (json!({ "to": [] }), "to"),
            (json!({ "to": ["Lan <lan@cust"] }), "to[0]"),
            (json!({ "subject": "a\r\nBcc: x@y.example" }), "subject"),
            (json!({ "attachments": [{ "uploadId": unknown }] }), "attachments[0].uploadId"),
            (json!({ "attachments": [{ "uploadId": upload }, {}] }), "attachments[1].uploadId"),
            (json!({ "attachments": [{ "uploadId": upload, "section": "1" }] }), "attachments[0].uploadId"),
            (json!({ "attachments": [{ "messageId": unknown, "section": "1" }] }), "attachments[0].messageId"),
            (json!({ "attachments": [{ "messageId": received, "section": "9" }] }), "attachments[0].section"),
            (json!({ "attachments": [{ "uploadId": upload, "contentId": "a b" }] }), "attachments[0].contentId"),
        ] {
            rig.is_not_sent(members).await.is_invalid(&[field]);
        }
    }

    async fn a_mailbox_writes_from_each_of_its_addresses(store) {
        let rig = MailRig::new(store).await;
        let sent = rig.sent_with(json!({ "from": "Somebody Else <HELLO@example.com>" })).await;
        assert_eq!((sent.from_name.as_deref(), sent.from_address.as_deref()), (Some("Anna Ngô"), Some(HELLO)));
    }

    async fn a_mailbox_sends_as_much_as_it_may(store) {
        let rig = MailRig::with(store, with_settings(&[("Mail:DailySendLimit", "1")])).await;
        let refused = rig.is_not_sent(json!({ "to": [LAN, BAO] })).await;
        assert_eq!(refused.header("Retry-After"), Some("41400"), "the next day begins in eleven and a half hours");
        assert_eq!(refused["limit"], 1);
        has_reason(refused, ErrorCode::RateLimited, "daily_limit");
        rig.change_mailbox(&rig.mailbox, |mailbox| mailbox.daily_send_limit = Some(0)).await;
        has_reason(rig.is_not_sent(json!({})).await, ErrorCode::Forbidden, "sending_not_allowed");
        rig.change_mailbox(&rig.mailbox, |mailbox| mailbox.quota_bytes = Some(100)).await;
        has_reason(rig.is_not_sent(json!({})).await, ErrorCode::Conflict, "mailbox_full");
        rig.change_mailbox(&rig.mailbox, |_| ()).await;
        rig.sent_with(json!({})).await;
        rig.clock.advance(DAY / 2);
        let anna = rig.signed_in("anna").await;
        anna.post(&rig.path("/send"), written(json!({}))).await.is_accepted();
    }

    async fn the_platform_is_warned_when_sent_mail_fills_a_mailbox(store) {
        let rig = MailRig::new(store).await;
        let size = rig.sent_with(json!({})).await.size;
        rig.change_mailbox(&rig.mailbox, |mailbox| mailbox.quota_bytes = Some(2 * size + size / 10)).await;
        assert!(rig.platform_events_queued().await.is_empty());
        rig.sent_with(json!({})).await;
        assert_eq!(only(rig.platform_events_queued().await).event_type, "mailbox.quota.warning");
    }

    async fn mail_is_marked_and_moved(store) {
        let rig = MailRig::new(store).await;
        let first = rig.received(&letter("one", "first")).await;
        let second = rig.received(&letter("two", "second")).await;
        let (inbox, archive) = (rig.folder(MailFolderRole::Inbox).await, rig.folder(MailFolderRole::Archive).await);
        let marks = json!({ "messageIds": [id_of(&first), id_of(&first)], "isSeen": true, "isFlagged": true });
        let changed = rig.post("/messages/update", marks).await.is_ok();
        let [only_one] = items_of(&changed["changed"]) else {
            panic!("one message is changed: {changed:?}");
        };
        let expected = json!({
            "id": id_of(&first),
            "threadId": ids::compact(first.thread_id),
            "folderId": inbox,
            "previousFolderId": inbox,
            "isSeen": true,
            "isFlagged": true,
            "keywords": [],
            "changeSequence": only_one["changeSequence"],
        });
        assert_eq!(*only_one, expected);

        let threads = json!({ "folderId": inbox, "ids": [ids::compact(second.thread_id)] });
        let moved = json!({ "threads": threads, "isSeen": true, "moveToFolderId": archive });
        let moved = rig.post("/messages/update", moved).await.is_ok();
        assert_eq!(items_of(&moved["changed"])[0]["folderId"], archive);
        assert_eq!(id_of(&only(rig.mail(MailFolderRole::Archive).await)), id_of(&second));
        let back = json!({ "messageIds": [id_of(&first)], "isSeen": false });
        rig.post("/messages/update", back).await.is_ok();
        assert_eq!(rig.mail(MailFolderRole::Inbox).await[0].flags, MailFlags::FLAGGED);
    }

    async fn an_unclear_change_is_refused(store) {
        let rig = MailRig::new(store).await;
        let id = id_of(&rig.received(&letter("one", "first")).await);
        let (unknown, inbox) = (ids::compact(ids::new_id()), rig.folder(MailFolderRole::Inbox).await);
        let too_many: Vec<_> = (0..1001).map(|_| ids::compact(ids::new_id())).collect();
        let threads = json!({ "folderId": inbox, "ids": [] });
        for (body, field) in [
            (json!({ "messageIds": [id] }), "$"),
            (json!({ "isSeen": true }), "messageIds"),
            (json!({ "isSeen": true, "messageIds": [] }), "messageIds"),
            (json!({ "isSeen": true, "messageIds": too_many }), "messageIds"),
            (json!({ "isSeen": true, "messageIds": [id], "threads": threads }), "messageIds"),
            (json!({ "isSeen": true, "threads": threads }), "threads.ids"),
            (json!({ "messageIds": [id], "moveToFolderId": unknown }), "moveToFolderId"),
        ] {
            rig.post("/messages/update", body).await.is_invalid(&[field]);
        }

        let nothing = json!({ "messageIds": [unknown], "isSeen": true });
        assert_eq!(rig.post("/messages/update", nothing).await.is_ok().json, json!({ "changed": [] }));
        assert_eq!(rig.mail(MailFolderRole::Inbox).await[0].flags, MailFlags::NONE);
    }

    async fn mail_is_deleted_for_good_only_from_trash_spam_and_drafts(store) {
        let rig = MailRig::new(store).await;
        let received = rig.received(&letter("one", "first")).await;
        let mut others = Vec::new();
        for role in [MailFolderRole::Trash, MailFolderRole::Spam, MailFolderRole::Drafts] {
            others.push(id_of(&rig.add_mail(&rig.mailbox, role, MailFlags::NONE, &letter("two", "x")).await));
        }

        let all = [others.clone(), vec![id_of(&received)]].concat();
        let refused = rig.post("/messages/delete", json!({ "messageIds": all })).await;
        has_reason(refused, ErrorCode::Conflict, "not_in_trash");
        let answer = rig.post("/messages/delete", json!({ "messageIds": others })).await.is_ok();
        assert_eq!(answer.json, json!({ "deleted": 3 }));
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 1);
        assert!(rig.mail(MailFolderRole::Trash).await.is_empty());
        let again = rig.post("/messages/delete", json!({ "messageIds": others })).await.is_ok();
        assert_eq!(again.json, json!({ "deleted": 0 }));
    }

    async fn moving_mail_into_or_out_of_spam_teaches_the_filter(store) {
        let rspamd = LoopbackHttp::answering(http_response(200, "{\"success\":true}")).await;
        let url: &'static str = rspamd.url("").leak();
        let settings = [("SpamFilter:Rspamd:Url", url), ("SpamFilter:Rspamd:LearnUrl", url)];
        let rig = MailRig::with(store, with_settings(&settings)).await;
        let message = rig.received(&letter("Prize", "You won")).await;
        let path_of = |call: usize| {
            let calls = rspamd.calls();
            let line = calls.get(call).map(|call| call.request_line.clone()).unwrap_or_default();
            line.split(' ').nth(1).map(str::to_owned)
        };
        for (role, lessons) in [
            (MailFolderRole::Archive, 0),
            (MailFolderRole::Spam, 1),
            (MailFolderRole::Trash, 1),
            (MailFolderRole::Spam, 2),
            (MailFolderRole::Inbox, 3),
        ] {
            let folder = rig.folder(role).await;
            let moved = json!({ "messageIds": [id_of(&message)], "moveToFolderId": folder });
            rig.post("/messages/update", moved).await.is_ok();
            eventually("the filter has learned", async || rspamd.call_count() == lessons).await;
        }

        let paths = [path_of(0), path_of(1), path_of(2)].map(Option::unwrap_or_default);
        assert_eq!(paths, ["/learnspam", "/learnspam", "/learnham"]);
        assert!(rspamd.calls()[0].body.starts_with(b"From: Lan"));
    }
}
