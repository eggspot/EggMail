use std::ops::Deref;

use bytes::Bytes;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{MailFlags, MailFolderRole, MailMessageKind};
use http::Method;
use serde_json::{Value, json};
use time::macros::datetime;
use url::form_urlencoded::byte_serialize;

use crate::action_rig::eventually;
use crate::api_mail::{MailRig, has_reason, letter};
use crate::api_rig::{Answer, with_settings};
use crate::mail_import::LASTING_SESSIONS;
use crate::stores::{DAY, HOUR, TestStore, only};

const SMALL_MESSAGES: (&str, &str) = ("Smtp:MaxMessageSize", "2048");
const PART_BYTES: usize = 2048 + 64 * 1024;

struct FileRig {
    mail: MailRig,
    id: String,
}

impl Deref for FileRig {
    type Target = MailRig;

    fn deref(&self) -> &MailRig {
        &self.mail
    }
}

struct SentPart<'a> {
    file: &'a str,
    folder: Option<&'a str>,
    size: usize,
    offset: usize,
    content: &'a [u8],
}

impl<'a> SentPart<'a> {
    fn whole(file: &'a str, content: &'a [u8]) -> Self {
        Self { file, folder: None, size: content.len(), offset: 0, content }
    }

    fn of(file: &'a str, content: &'a [u8], offset: usize) -> Self {
        let end = content.len().min(offset + PART_BYTES);
        Self { file, folder: None, size: content.len(), offset, content: &content[offset..end] }
    }
}

impl FileRig {
    async fn new(store: TestStore) -> Self {
        let mail = MailRig::with(store, with_settings(&[&[SMALL_MESSAGES][..], &LASTING_SESSIONS].concat())).await;
        let id = mail.post("/imports", json!({ "source": "file", "name": "Old mail" })).await.is_created().id();
        Self { mail, id }
    }

    async fn add(&self, part: SentPart<'_>) -> Answer {
        let SentPart { file, folder, size, offset, content } = part;
        let encoded = |text: &str| byte_serialize(text.as_bytes()).collect::<String>();
        let folder = folder.map(|folder| format!("&folder={}", encoded(folder))).unwrap_or_default();
        let query = format!("file={}&size={size}&offset={offset}{folder}", encoded(file));
        let path = self.path(&format!("/imports/{}/content?{query}", self.id));
        self.anna.send(Method::PUT, &path, Some("application/octet-stream"), Bytes::copy_from_slice(content)).await
    }

    async fn add_file(&self, file: &str, content: &[u8]) -> Answer {
        let mut offset = 0;
        loop {
            let import = self.add(SentPart::of(file, content, offset)).await.is_ok();
            let next = import["upload"]["nextOffset"].as_u64().expect("a number") as usize;
            assert!(next > offset, "{import:?}");
            if next == content.len() {
                return import;
            }

            offset = next;
        }
    }

    async fn change_state(&self, action: &str) -> Answer {
        self.anna.post_nothing(&self.path(&format!("/imports/{}/{action}", self.id))).await
    }

    async fn state(&self) -> Answer {
        self.get(&format!("/imports/{}", self.id)).await.is_ok()
    }
}

fn mbox(messages: &[String]) -> Vec<u8> {
    let entry = |message: &String| {
        format!("From 1637@xxx Tue Mar 05 12:34:56 +0000 2019\r\n{}\r\n", message.replace("\r\nFrom ", "\r\n>From "))
    };
    messages.iter().map(entry).collect::<String>().into_bytes()
}

fn labeled(labels: &str, subject: &str, text: &str) -> String {
    format!("X-Gmail-Labels: {labels}\r\nDate: Tue, 5 Mar 2019 12:34:56 +0000\r\n{}", letter(subject, text))
}

fn counts_of(import: &Answer) -> (i64, i64) {
    let count = |name: &str| import[name].as_i64().expect("a number");
    (count("copiedMessages"), count("skippedMessages"))
}

on_both_stores! {
    async fn an_exported_account_keeps_its_folders_and_marks(store) {
        let rig = FileRig::new(store).await;
        let started = rig.state().await;
        assert_eq!((started.string("state"), started.string("name")), ("running", "Old mail"));
        assert_eq!((&started["upload"], &started["totalMessages"]), (&Value::Null, &Value::Null));
        let content = mbox(&[
            labeled("Inbox,Unread,Starred", "one", "Hello\r\nFrom here on"),
            labeled("Archived,Opened,Customers", "two", "text"),
            labeled("Spam,Unread", "offer", "text"),
            "no header at all\r\n".to_owned(),
        ]);
        let import = rig.add(SentPart::whole("Takeout/All mail.mbox", &content)).await.is_ok();
        assert_eq!(counts_of(&import), (2, 0));
        assert_eq!(import["notCopied"], json!({ "leftOut": 1, "tooLarge": 0, "unreadable": 1 }));
        let upload = json!({ "file": "Takeout/All mail.mbox", "size": content.len(), "nextOffset": content.len() });
        assert_eq!(import["upload"], upload);

        let one = only(rig.mail(MailFolderRole::Inbox).await);
        assert_eq!((one.kind, one.flags), (MailMessageKind::Imported, MailFlags::FLAGGED));
        assert_eq!(one.received_at, datetime!(2019-03-05 12:34:56 UTC));
        let text = rig.mail_text(&one).await;
        assert!(text.contains("\r\nFrom here on") && !text.contains("X-Gmail-Labels"), "{text}");
        let folders = rig.get("/folders").await.is_ok();
        let customers = folders.items().iter().find(|folder| folder["name"] == "Customers");
        assert_eq!(customers.expect("a folder for the label")["messageCount"], 1);

        let finished = rig.change_state("finish").await.is_ok();
        assert_eq!((finished.string("state"), &finished["problem"]), ("completed", &Value::Null));
        let more = rig.add(SentPart::whole("more.mbox", &content)).await;
        has_reason(more, ErrorCode::Conflict, "import_state");
    }

    async fn a_large_file_arrives_in_parts_and_a_message_that_is_too_large_is_left_out(store) {
        let rig = FileRig::new(store).await;
        let mut messages: Vec<_> =
            (0..300).map(|number| letter(&format!("number {number}"), &"some text\r\n".repeat(50))).collect();
        messages.insert(150, letter("large", &"much text\r\n".repeat(20_000)));
        let import = rig.add_file("Work.mbox", &mbox(&messages)).await;
        assert_eq!(counts_of(&import), (300, 0));
        assert_eq!(import["notCopied"], json!({ "leftOut": 0, "tooLarge": 1, "unreadable": 0 }));
        assert_eq!(import["folders"][0]["folder"], "Work");
        assert_eq!(import["folders"].as_array().map(Vec::len), Some(1));
    }

    async fn single_messages_are_added_once(store) {
        let rig = FileRig::new(store).await;
        let message = letter("one", "text");
        for (file, folder, counts) in
            [("a.eml", None, (1, 0)), ("a copy.eml", None, (1, 1)), ("b.eml", Some("Inbox"), (1, 2))]
        {
            let part = SentPart { folder, ..SentPart::whole(file, message.as_bytes()) };
            assert_eq!(counts_of(&rig.add(part).await.is_ok()), counts, "{file}");
        }

        let other = letter("two", "text");
        rig.add(SentPart { folder: Some("Inbox"), ..SentPart::whole("c.eml", other.as_bytes()) }).await.is_ok();
        assert_eq!(only(rig.mail(MailFolderRole::Inbox).await).subject.as_deref(), Some("two"));
        let import = rig.state().await;
        let folders = import["folders"].as_array().expect("a list");
        let names: Vec<_> = folders.iter().map(|folder| (&folder["role"], &folder["folder"])).collect();
        assert_eq!(names, [(&Value::Null, &json!("Imported")), (&json!("inbox"), &Value::Null)]);
    }

    async fn a_part_at_the_wrong_place_or_of_the_wrong_length_changes_nothing(store) {
        let rig = FileRig::new(store).await;
        let messages: Vec<_> =
            (0..200).map(|number| letter(&format!("number {number}"), &"some text\r\n".repeat(50))).collect();
        let content = mbox(&messages);
        let early = rig.add(SentPart::of("a.mbox", &content, PART_BYTES)).await.is_problem(ErrorCode::Conflict);
        assert_eq!((early.string("reason"), &early["nextOffset"]), ("wrong_offset", &json!(0)));
        let first = rig.add(SentPart::of("a.mbox", &content, 0)).await.is_ok();
        let next = &first["upload"]["nextOffset"];
        let again = rig.add(SentPart::of("a.mbox", &content, 7)).await.is_problem(ErrorCode::Conflict);
        assert_eq!((again.string("reason"), &again["nextOffset"]), ("wrong_offset", next));

        let short = SentPart { content: &content[..100], ..SentPart::of("a.mbox", &content, 0) };
        rig.add(short).await.is_invalid(&["$"]);
        rig.add(SentPart { size: 0, ..SentPart::whole("a.mbox", b"") }).await.is_invalid(&["size"]);
        for (file, content) in [("mail.zip", &b"PK\x03\x04 an archive"[..]), ("notes.txt", b"just some text")] {
            has_reason(rig.add(SentPart::whole(file, content)).await, ErrorCode::Conflict, "no_mail_in_file");
        }

        assert_eq!(rig.state().await["upload"], first["upload"]);
        let unfinished = rig.change_state("finish").await.is_problem(ErrorCode::Conflict);
        assert_eq!((unfinished.string("reason"), &unfinished["nextOffset"]), ("upload_unfinished", next));
        has_reason(rig.change_state("pause").await, ErrorCode::Conflict, "import_state");
        assert_eq!(rig.change_state("cancel").await.is_ok()["state"], "cancelled");
        has_reason(
            rig.anna.post(&rig.path(&format!("/imports/{}/run-again", rig.id)), json!({ "password": "a" })).await,
            ErrorCode::Conflict,
            "not_repeatable",
        );
    }

    async fn a_part_that_did_not_fit_is_sent_again_when_there_is_room(store) {
        let rig = FileRig::new(store).await;
        let full = rig.change_mailbox(&rig.mailbox, |mailbox| mailbox.quota_bytes = Some(150)).await;
        let content = mbox(&[letter("one", "text"), letter("two", "text")]);
        has_reason(rig.add(SentPart::whole("a.mbox", &content)).await, ErrorCode::Conflict, "mailbox_full");
        assert_eq!(rig.state().await["upload"], Value::Null);

        rig.change_mailbox(&full, |mailbox| mailbox.quota_bytes = None).await;
        let import = rig.add(SentPart::whole("a.mbox", &content)).await.is_ok();
        assert_eq!(counts_of(&import), (1, 1));
    }

    async fn an_import_nobody_adds_files_to_is_closed_after_a_day(store) {
        let rig = FileRig::new(store).await;
        let maintenance = &rig.server.api.maintenance;
        let state_after_maintenance = async || {
            assert!(maintenance.start());
            eventually("the run ends", async || !maintenance.state().is_running).await;
            rig.state().await
        };
        rig.pass(DAY - HOUR);
        rig.add(SentPart::whole("a.eml", letter("one", "text").as_bytes())).await.is_ok();
        rig.pass(DAY - HOUR);
        assert_eq!(state_after_maintenance().await["state"], "running");
        rig.pass(HOUR);
        let import = state_after_maintenance().await;
        assert_eq!((import.string("state"), import.string("problem")), ("failed", "not_continued"));
        assert_eq!(counts_of(&import), (1, 0));
    }
}
