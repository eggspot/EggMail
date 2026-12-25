use eggmail_core::{ids, timestamps};
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{MailFlags, MailFolderRole, MailMessage, Mailbox};
use serde_json::{Value, json};

use crate::api_mail::{ANNA, LAN, MailRig, letter, letter_with};
use crate::api_rig::{Answer, items_of, texts_of};
use crate::stores::{HOUR, MINUTE, TestStore};

const NEWSLETTER: &str = "From: Shop <shop@store.example>\r\nSender: mailer@store.example\r\n\
    Reply-To: help@store.example\r\nTo: Anna <anna@example.com>, bao@customer.example\r\nCc: hello@example.com\r\n\
    Subject: =?UTF-8?B?QsOhbyBjw6Fv?=\r\nMessage-ID: <news@x>\r\nIn-Reply-To: <a@x>\r\nReferences: <a@x> <b@x>\r\n\
    Date: Mon, 12 Oct 2026 10:00:00 +0700\r\nMIME-Version: 1.0\r\n\
    Content-Type: multipart/mixed; boundary=\"M\"\r\n\r\n\
    --M\r\nContent-Type: multipart/alternative; boundary=\"A\"\r\n\r\n\
    --A\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello Anna\r\n\
    --A\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p onclick=\"x()\">Hello <b>Anna</b></p>\r\n--A--\r\n\
    --M\r\nContent-Type: text/html; name=\"page.html\"\r\n\
    Content-Disposition: attachment; filename=\"page.html\"\r\n\r\n<script>alert(1)</script>\r\n--M--\r\n";

fn reply(from: &str, subject: &str, answers: &str) -> String {
    let headers = format!("From: {from}\r\nTo: {LAN}\r\nIn-Reply-To: <{answers}@x>\r\n");
    letter_with(&headers, subject, "An answer")
}

fn id_of(message: &MailMessage) -> String {
    ids::compact(message.id)
}

impl MailRig {
    async fn mail_of(&self, role: MailFolderRole, flags: MailFlags, text: &str) -> MailMessage {
        self.clock.advance(MINUTE);
        self.add_mail(&self.mailbox, role, flags, text).await
    }

    async fn conversations(&self, role: MailFolderRole, rest: &str) -> Answer {
        self.get(&format!("/threads?folderId={}{rest}", self.folder(role).await)).await.is_ok()
    }

    async fn found(&self, query: &str) -> Vec<String> {
        let found = self.get(&format!("/messages?{query}")).await.is_ok();
        texts_of(found.items(), "subject").into_iter().map(str::to_owned).collect()
    }
}

impl TestStore {
    async fn sequence_of(&self, mailbox: &Mailbox) -> i64 {
        let usage = self.mail.usage(&[mailbox.id]).await.expect("the mailbox is readable");
        usage.first().expect("the mailbox has mail").change_sequence
    }
}

on_both_stores! {
    async fn a_conversation_is_listed_once_with_everyone_who_wrote_in_it(store) {
        let rig = MailRig::new(store).await;
        rig.mail_of(MailFolderRole::Inbox, MailFlags::SEEN, &letter("Order", "Two boxes please")).await;
        let anna = format!("Anna <{ANNA}>");
        rig.mail_of(MailFolderRole::Sent, MailFlags::SEEN, &reply(&anna, "Re Order", "Order")).await;
        let bao = reply("bao@customer.example", "Re Re Order", "Re-Order");
        let latest = rig.mail_of(MailFolderRole::Inbox, MailFlags::FLAGGED, &bao).await;
        let draft = MailFlags::DRAFT | MailFlags::SEEN;
        rig.mail_of(MailFolderRole::Drafts, draft, &reply(&anna, "Re Order", "Re-Re-Order")).await;
        rig.mail_of(MailFolderRole::Inbox, MailFlags::NONE, NEWSLETTER).await;

        let listed = rig.conversations(MailFolderRole::Inbox, "").await;
        let [newsletter, order] = listed.items() else {
            panic!("two conversations are expected: {listed:?}");
        };
        let expected = json!({
            "id": ids::compact(latest.thread_id),
            "folderId": rig.folder(MailFolderRole::Inbox).await,
            "latestAt": timestamps::iso_milliseconds(latest.received_at),
            "messageCount": 4,
            "folderMessageCount": 2,
            "unseenCount": 1,
            "participants": [
                { "name": "Lan", "address": LAN, "isMe": false },
                { "name": "Anna", "address": ANNA, "isMe": true },
                { "address": "bao@customer.example", "isMe": false },
            ],
            "isFlagged": true,
            "hasDraft": true,
            "hasAttachment": false,
            "keywords": [],
            "latest": order["latest"],
        });
        assert_eq!(*order, expected);
        assert_eq!(order["latest"]["id"], id_of(&latest));
        assert_eq!((&newsletter["hasAttachment"], &newsletter["hasDraft"]), (&json!(true), &json!(false)));
        assert_eq!(rig.conversations(MailFolderRole::Sent, "").await.items().len(), 1);
        assert!(rig.conversations(MailFolderRole::Trash, "").await.items().is_empty());
    }

    async fn a_long_list_of_people_keeps_the_first_and_the_latest(store) {
        let rig = MailRig::new(store).await;
        rig.mail_of(MailFolderRole::Inbox, MailFlags::NONE, &letter("Lunch", "When?")).await;
        for number in 1..=6 {
            let answer = reply(&format!("p{number}@customer.example"), &format!("Answer {number}"), "Lunch");
            rig.mail_of(MailFolderRole::Inbox, MailFlags::NONE, &answer).await;
        }

        let listed = rig.conversations(MailFolderRole::Inbox, "").await;
        let people = items_of(&listed.items()[0]["participants"]);
        let latest = [3, 4, 5, 6].map(|number| format!("p{number}@customer.example"));
        let addresses = texts_of(people, "address");
        assert_eq!((addresses[0], &addresses[1..]), (LAN, &latest.each_ref().map(String::as_str)[..]));
    }

    async fn conversations_are_read_page_by_page(store) {
        let rig = MailRig::new(store).await;
        for subject in ["one", "two", "three"] {
            rig.mail_of(MailFolderRole::Inbox, MailFlags::NONE, &letter(subject, "text")).await;
        }

        let first = rig.conversations(MailFolderRole::Inbox, "&limit=2").await;
        let rest = format!("&limit=2&cursor={}", first.string("next_cursor"));
        let second = rig.conversations(MailFolderRole::Inbox, &rest).await;
        let subjects = [first.items(), second.items()].concat();
        let subjects: Vec<_> = subjects.iter().map(|thread| &thread["latest"]["subject"]).collect();
        assert_eq!(subjects, ["three", "two", "one"]);
        assert_eq!(second["next_cursor"], Value::Null);
        rig.get("/threads").await.is_invalid(&["folderId"]);
        rig.get("/threads?folderId=x&limit=201").await.is_invalid(&["folderId", "limit"]);
    }

    async fn an_opened_conversation_leaves_out_what_was_thrown_away(store) {
        let rig = MailRig::new(store).await;
        let kept = rig.mail_of(MailFolderRole::Inbox, MailFlags::NONE, &letter("Order", "Two boxes")).await;
        let lan = format!("Lan <{LAN}>");
        let gone = rig.mail_of(MailFolderRole::Trash, MailFlags::NONE, &reply(&lan, "Re Order", "Order")).await;
        assert_eq!(gone.thread_id, kept.thread_id);
        let path = format!("/threads/{}", ids::compact(kept.thread_id));
        let shown = rig.get(&path).await.is_ok();
        assert_eq!(shown.string("id"), ids::compact(kept.thread_id));
        assert_eq!(texts_of(items_of(&shown["messages"]), "id"), [id_of(&kept)]);
        let trash = rig.folder(MailFolderRole::Trash).await;
        let shown = rig.get(&format!("{path}?folderId={trash}")).await.is_ok();
        assert_eq!(texts_of(items_of(&shown["messages"]), "id"), [id_of(&kept), id_of(&gone)]);

        let alone = rig.mail_of(MailFolderRole::Spam, MailFlags::NONE, &letter("Prize", "You won")).await;
        let path = format!("/threads/{}", ids::compact(alone.thread_id));
        rig.get(&path).await.is_problem(ErrorCode::NotFound);
        for unknown in [ids::compact(ids::new_id()), "x".to_owned()] {
            rig.get(&format!("/threads/{unknown}")).await.is_problem(ErrorCode::NotFound);
        }
    }

    async fn a_message_is_shown_with_its_parts(store) {
        let rig = MailRig::new(store).await;
        let message = rig.received(NEWSLETTER).await;
        let shown = rig.anna.get(&rig.message_path(&message, "")).await.is_ok();
        let expected = json!({
            "id": id_of(&message),
            "threadId": ids::compact(message.thread_id),
            "folderId": ids::compact(message.folder_id),
            "kind": "received",
            "receivedAt": "2026-10-12T12:30:00.000Z",
            "sentAt": "2026-10-12T03:00:00.000Z",
            "subject": "Báo cáo",
            "from": { "name": "Shop", "address": "shop@store.example" },
            "recipients": [
                { "name": "Anna", "address": ANNA },
                { "address": "bao@customer.example" },
                { "address": "hello@example.com" },
            ],
            "recipientCount": 3,
            "snippet": "Hello Anna",
            "size": NEWSLETTER.len(),
            "isSeen": false,
            "isFlagged": false,
            "isAnswered": false,
            "isForwarded": false,
            "isDraft": false,
            "attachmentCount": 1,
            "deliveryState": null,
            "keywords": [],
            "isExternal": false,
            "changeSequence": message.change_sequence,
            "sender": { "address": "mailer@store.example" },
            "replyTo": [{ "address": "help@store.example" }],
            "to": [{ "name": "Anna", "address": ANNA }, { "address": "bao@customer.example" }],
            "cc": [{ "address": "hello@example.com" }],
            "bcc": [],
            "messageId": message.message_id_header,
            "inReplyTo": message.in_reply_to,
            "references": shown["references"],
            "text": shown["text"],
            "html": shown["html"],
            "isTruncated": false,
            "attachments": [{
                "section": "2",
                "fileName": "page.html",
                "contentType": "text/html",
                "size": "<script>alert(1)</script>".len(),
                "isInline": false,
                "contentId": null,
            }],
            "verdict": null,
            "delivery": null,
            "draft": null,
            "receiptAskedBy": null,
            "asksForReceipt": false,
            "unsubscribe": null,
            "hasInvitation": false,
        });
        assert_eq!(shown.json, expected);
        assert_eq!(items_of(&shown["references"]).len(), 2);
        assert!(shown.string("text").contains("Hello Anna"));
        assert!(shown.string("html").contains("onclick"), "the page is shown as it was sent: clients clean it");
        rig.get(&format!("/messages/{}", ids::compact(ids::new_id()))).await.is_problem(ErrorCode::NotFound);
    }

    async fn nothing_in_a_downloaded_part_can_run_in_the_browser(store) {
        let rig = MailRig::new(store).await;
        let message = rig.received(NEWSLETTER).await;
        let raw = rig.anna.get(&rig.message_path(&message, "/raw")).await.is_ok();
        assert_eq!(raw.text(), NEWSLETTER);
        assert_eq!(raw.header("Content-Type"), Some("message/rfc822"));
        let attachment = rig.anna.get(&rig.message_path(&message, "/attachments/2")).await.is_ok();
        assert_eq!(attachment.text(), "<script>alert(1)</script>");
        assert_eq!(attachment.header("Content-Type"), Some("application/octet-stream"));
        assert_eq!(attachment.header("X-Original-Content-Type"), Some("text/html"));
        assert_eq!(attachment.header("Content-Disposition"), Some("attachment; filename=\"page.html\""));
        for answer in [&raw, &attachment] {
            assert_eq!(answer.header("Content-Security-Policy"), Some("default-src 'none'; sandbox"));
            assert_eq!(answer.header("X-Content-Type-Options"), Some("nosniff"));
            assert!(answer.header("Content-Disposition").is_some_and(|value| value.starts_with("attachment;")));
        }

        for section in ["1", "3", "0", "2.1.1", "x"] {
            let path = rig.message_path(&message, &format!("/attachments/{section}"));
            rig.anna.get(&path).await.is_problem(ErrorCode::NotFound);
        }
    }

    async fn mail_is_found_by_words_and_operators(store) {
        let rig = MailRig::new(store).await;
        let start = rig.now();
        rig.mail_of(MailFolderRole::Inbox, MailFlags::NONE, &letter("Invoice 42", "Payment is due")).await;
        rig.mail_of(MailFolderRole::Inbox, MailFlags::SEEN, NEWSLETTER).await;
        rig.clock.advance(HOUR);
        let bao = letter_with("From: Bao <bao@customer.example>\r\n", "Old invoice", "from: is a word here");
        rig.mail_of(MailFolderRole::Archive, MailFlags::FLAGGED, &bao).await;
        rig.mail_of(MailFolderRole::Trash, MailFlags::NONE, &letter("Wrong invoice", "Gone")).await;
        let later = timestamps::iso_milliseconds(start + HOUR / 2);
        let inbox = rig.folder(MailFolderRole::Inbox).await;
        let (invoice, newsletter, old, wrong) = ("Invoice 42", "Báo cáo", "Old invoice", "Wrong invoice");
        for (query, expected) in [
            (String::new(), vec![old, newsletter, invoice]),
            ("q=invoice".to_owned(), vec![old, invoice]),
            ("q=BAO%20CAO".to_owned(), vec![newsletter]),
            ("q=invoice%20in:anywhere".to_owned(), vec![wrong, old, invoice]),
            ("q=invoice&includeDiscarded=true".to_owned(), vec![wrong, old, invoice]),
            ("q=invoice%20in:trash".to_owned(), vec![wrong]),
            ("q=in:Inbox".to_owned(), vec![newsletter, invoice]),
            ("q=in:nowhere%20invoice".to_owned(), vec![]),
            ("q=from:bao".to_owned(), vec![old]),
            ("q=from:bao&from=lan".to_owned(), vec![invoice]),
            ("q=has:attachment".to_owned(), vec![newsletter]),
            ("attachment=false".to_owned(), vec![old, invoice]),
            ("q=is:unread".to_owned(), vec![old, invoice]),
            ("q=is:unread&seen=true".to_owned(), vec![newsletter]),
            ("q=is:starred".to_owned(), vec![old]),
            (format!("after={later}"), vec![old]),
            (format!("q=before:{later}%20invoice"), vec![invoice]),
            (format!("folderId={inbox}&q=in:trash"), vec![newsletter, invoice]),
            ("q=%22payment%20is%20due%22".to_owned(), vec![invoice]),
            ("q=colour:blue".to_owned(), vec![]),
        ] {
            assert_eq!(rig.found(&query).await, expected, "{query}");
        }

        rig.get("/messages?after=soon&seen=maybe&limit=0").await.is_invalid(&["seen", "after", "limit"]);
        rig.get(&format!("/messages?q={}", "x".repeat(501))).await.is_invalid(&["q"]);
    }

    async fn a_search_goes_on_with_its_cursor(store) {
        let rig = MailRig::new(store).await;
        for subject in ["report one", "report two", "report three"] {
            rig.mail_of(MailFolderRole::Inbox, MailFlags::NONE, &letter(subject, "text")).await;
        }

        let first = rig.get("/messages?q=report&limit=2").await.is_ok();
        assert_eq!(texts_of(first.items(), "subject"), ["report three", "report two"]);
        let rest = format!("q=report&limit=2&cursor={}", first.string("next_cursor"));
        assert_eq!(rig.found(&rest).await, ["report one"]);
    }

    async fn an_app_catches_up_with_what_changed(store) {
        let rig = MailRig::new(store).await;
        let first = rig.received(&letter("one", "text")).await;
        let start = rig.get("/changes").await.is_ok();
        assert_eq!(texts_of(items_of(&start["messages"]), "id"), [id_of(&first)]);
        let since = start["nextSince"].as_i64().expect("a number");
        assert_eq!(since, rig.sequence_of(&rig.mailbox).await);

        let second = rig.received(&letter("two", "text")).await;
        let trash = rig.folder(MailFolderRole::Trash).await;
        let throw_away = json!({ "messageIds": [id_of(&first)], "moveToFolderId": trash });
        rig.post("/messages/update", throw_away).await.is_ok();
        let changes = rig.get(&format!("/changes?since={since}")).await.is_ok();
        assert_eq!((&changes["hasMore"], &changes["needsResync"]), (&json!(false), &json!(false)));
        let mut changed = texts_of(items_of(&changes["messages"]), "id");
        changed.sort_unstable();
        let mut expected = [id_of(&first), id_of(&second)];
        expected.sort_unstable();
        assert_eq!(changed, expected);
        let [removal] = items_of(&changes["removals"]) else {
            panic!("one removal is expected: {changes:?}");
        };
        assert_eq!((&removal["messageId"], &removal["wasMoved"]), (&json!(id_of(&first)), &json!(true)));
        assert_eq!(removal["folderId"], ids::compact(first.folder_id));
        let folders = items_of(&changes["folders"]);
        assert_eq!(folders.len(), 6, "all folders, changed or not");
        let counted: i64 = folders.iter().filter_map(|folder| folder["messageCount"].as_i64()).sum();
        assert_eq!(counted, 2);

        let nothing = rig.get(&format!("/changes?since={}", changes["nextSince"])).await.is_ok();
        assert!(items_of(&nothing["messages"]).is_empty() && items_of(&nothing["removals"]).is_empty());
        let ahead = rig.get("/changes?since=100000").await.is_ok();
        assert_eq!(ahead["needsResync"], true);
        rig.get("/changes?limit=1001").await.is_invalid(&["limit"]);
        rig.get("/changes?since=-1").await.is_invalid(&["since"]);
    }
}
