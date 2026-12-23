use std::ops::Deref;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{
    DashboardRole, MailFlags, MailFolderRole, MailMessage, MailUpload, Mailbox, MailboxMember, MailboxPermission,
    MailboxStatus,
};
use http::Method;
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, ApiSetup, Client, texts_of};
use crate::stores::{DAY, START, TestStore};

pub(crate) const OWN_MAILBOXES: &str = "/api/v1/mail/mailboxes";
pub(crate) const ANNA: &str = "anna@example.com";
pub(crate) const HELLO: &str = "hello@example.com";
pub(crate) const LAN: &str = "lan@customer.example";
const GIBIBYTE: i64 = 1 << 30;

pub(crate) struct MailRig {
    pub(crate) rig: ApiRig,
    pub(crate) mailbox: Mailbox,
    pub(crate) anna: Client,
}

impl Deref for MailRig {
    type Target = ApiRig;

    fn deref(&self) -> &ApiRig {
        &self.rig
    }
}

impl MailRig {
    pub(crate) async fn new(store: TestStore) -> Self {
        Self::with(store, ApiSetup::default()).await
    }

    pub(crate) async fn with(store: TestStore, setup: ApiSetup) -> Self {
        let rig = ApiRig::with(store, setup).await;
        let mailbox = rig.open_mailbox(&rig.acme, ANNA, &[HELLO]).await;
        let mailbox = rig.change_mailbox(&mailbox, |mailbox| mailbox.display_name = "Anna Ngô".to_owned()).await;
        rig.mail.ensure_mailbox(mailbox.tenant_id, mailbox.id, rig.now()).await.expect("the folders are created");
        let anna = member_of(&rig, &mailbox, "anna", MailboxPermission::Manage).await;
        Self { rig, mailbox, anna }
    }

    pub(crate) async fn member(&self, name: &str, permission: MailboxPermission) -> Client {
        member_of(&self.rig, &self.mailbox, name, permission).await
    }

    pub(crate) fn path(&self, rest: &str) -> String {
        format!("{OWN_MAILBOXES}/{}{rest}", ids::compact(self.mailbox.id))
    }

    pub(crate) fn message_path(&self, message: &MailMessage, rest: &str) -> String {
        self.path(&format!("/messages/{}{rest}", ids::compact(message.id)))
    }

    pub(crate) async fn get(&self, rest: &str) -> Answer {
        self.anna.get(&self.path(rest)).await
    }

    pub(crate) async fn post(&self, rest: &str, body: Value) -> Answer {
        self.anna.post(&self.path(rest), body).await
    }

    pub(crate) async fn folder(&self, role: MailFolderRole) -> String {
        ids::compact(self.folder_of(&self.mailbox, role).await.expect("a standard folder").id)
    }

    pub(crate) async fn received(&self, text: &str) -> MailMessage {
        self.add_mail(&self.mailbox, MailFolderRole::Inbox, MailFlags::NONE, text).await
    }

    pub(crate) async fn mail(&self, role: MailFolderRole) -> Vec<MailMessage> {
        self.mail_in(&self.mailbox, role).await
    }
}

async fn member_of(rig: &ApiRig, mailbox: &Mailbox, name: &str, permission: MailboxPermission) -> Client {
    let user = rig.add_user(name, DashboardRole::Member, Some(&rig.acme)).await;
    let member = MailboxMember { mailbox_id: mailbox.id, user_id: user.id, permission, created_at: START };
    rig.config.set_mailbox_member(&member).await.expect("the member is saved");
    rig.signed_in(name).await
}

pub(crate) fn letter(subject: &str, text: &str) -> String {
    letter_with(&format!("From: Lan <{LAN}>\r\nTo: {ANNA}\r\n"), subject, text)
}

pub(crate) fn letter_with(headers: &str, subject: &str, text: &str) -> String {
    let id = subject.replace(' ', "-");
    format!("{headers}Subject: {subject}\r\nMessage-ID: <{id}@x>\r\n\r\n{text}\r\n")
}

#[track_caller]
pub(crate) fn has_reason(answer: Answer, code: ErrorCode, reason: &str) {
    assert_eq!(answer.is_problem(code).string("reason"), reason);
}

on_both_stores! {
    async fn a_person_sees_the_mailboxes_they_are_a_member_of(store) {
        let rig = MailRig::new(store).await;
        rig.open_mailbox(&rig.acme, "ben@example.com", &[]).await;
        rig.received(&letter("one", "first")).await;
        let mine = rig.anna.get(OWN_MAILBOXES).await.is_ok();
        let [mailbox] = mine.items() else {
            panic!("one mailbox is expected: {mine:?}");
        };
        let expected = json!({
            "id": ids::compact(rig.mailbox.id),
            "address": ANNA,
            "displayName": "Anna Ngô",
            "aliases": [HELLO],
            "permission": "manage",
            "isShared": false,
            "status": "active",
            "quotaBytes": 10 * GIBIBYTE,
            "usedBytes": rig.mail(MailFolderRole::Inbox).await[0].size,
            "messageCount": 1,
            "unseenCount": 1,
            "changeSequence": mailbox["changeSequence"],
        });
        assert_eq!(*mailbox, expected);
        assert_eq!(rig.get("").await.is_ok().json, expected);
        assert!(rig.signed_in("alice").await.get(OWN_MAILBOXES).await.is_ok().items().is_empty());
    }

    async fn a_mailbox_with_more_than_one_member_is_shared(store) {
        let rig = MailRig::new(store).await;
        assert_eq!(rig.get("").await.is_ok().json["isShared"], json!(false));
        let reader = rig.member("reader", MailboxPermission::Read).await;
        for client in [&rig.anna, &reader] {
            assert_eq!(client.get(OWN_MAILBOXES).await.is_ok().items()[0]["isShared"], json!(true));
        }
    }

    async fn a_person_sees_who_else_can_open_the_mailbox(store) {
        let rig = MailRig::new(store).await;
        let me = rig.get("/members").await.is_ok();
        assert_eq!(texts_of(me.items(), "permission"), ["manage"]);
        assert_eq!(me.items()[0]["isMe"], json!(true));

        let reader = rig.member("reader", MailboxPermission::Read).await;
        for (client, is_the_reader) in [(&rig.anna, false), (&reader, true)] {
            let both = client.get(&rig.path("/members")).await.is_ok();
            assert_eq!(both.items().len(), 2, "{both:?}");
            let added = both.items().iter().find(|member| member["userName"] == "reader").expect("the new member");
            assert_eq!((&added["permission"], &added["isMe"]), (&json!("read"), &json!(is_the_reader)));
        }
    }

    async fn a_mailbox_of_others_looks_like_one_that_does_not_exist(store) {
        let rig = MailRig::new(store).await;
        let nobody = format!("{OWN_MAILBOXES}/{}", ids::compact(ids::new_id()));
        for name in ["alice", "bob"] {
            let client = rig.signed_in(name).await;
            let there = client.get(&rig.path("/folders")).await.is_problem(ErrorCode::NotFound);
            let not_there = client.get(&format!("{nobody}/folders")).await.is_problem(ErrorCode::NotFound);
            assert_eq!(there["detail"], not_there["detail"]);
        }

        let deleted = rig.config.delete_mailbox(rig.mailbox.id, rig.now()).await;
        assert!(deleted.expect("the mailbox is deleted"));
        rig.get("").await.is_problem(ErrorCode::NotFound);
        assert!(rig.anna.get(OWN_MAILBOXES).await.is_ok().items().is_empty());
    }

    async fn a_person_who_changed_tenant_has_lost_the_mailbox(store) {
        let rig = MailRig::new(store).await;
        let path = format!("/api/v1/admin/users/{}", ids::compact(rig.user("anna").await.id));
        let globex = json!({ "tenantId": ids::compact(rig.globex.id) });
        rig.signed_in("root").await.patch(&path, globex).await.is_ok();
        let anna = rig.signed_in("anna").await;
        assert!(anna.get(OWN_MAILBOXES).await.is_ok().items().is_empty());
        anna.get(&rig.path("")).await.is_problem(ErrorCode::NotFound);
    }

    async fn each_permission_opens_its_part_of_a_mailbox(store) {
        let rig = MailRig::new(store).await;
        let reader = rig.member("reader", MailboxPermission::Read).await;
        let writer = rig.member("writer", MailboxPermission::Send).await;
        let message = rig.received(&letter("one", "first")).await;
        let (message, folder) = (ids::compact(message.id), rig.folder(MailFolderRole::Inbox).await);
        let reading = [
            String::new(),
            "/members".to_owned(),
            "/signature".to_owned(),
            "/contacts".to_owned(),
            "/changes".to_owned(),
            "/folders".to_owned(),
            format!("/threads?folderId={folder}"),
            "/messages".to_owned(),
            format!("/messages/{message}"),
            format!("/messages/{message}/raw"),
        ];
        let writing = [
            (Method::POST, "/folders".to_owned()),
            (Method::PATCH, format!("/folders/{folder}")),
            (Method::DELETE, format!("/folders/{folder}")),
            (Method::POST, format!("/folders/{folder}/empty")),
            (Method::POST, "/messages/update".to_owned()),
            (Method::POST, "/messages/delete".to_owned()),
            (Method::POST, "/drafts".to_owned()),
            (Method::PUT, format!("/drafts/{message}")),
            (Method::POST, "/uploads".to_owned()),
            (Method::DELETE, format!("/uploads/{message}")),
            (Method::POST, "/send".to_owned()),
        ];
        for rest in &reading {
            reader.get(&rig.path(rest)).await.is_ok();
        }

        for (method, rest) in &writing {
            let refused = reader.send_json(method.clone(), &rig.path(rest), "{}").await;
            has_reason(refused, ErrorCode::Forbidden, "permission_missing");
            let answer = writer.send_json(method.clone(), &rig.path(rest), "{}").await;
            assert_ne!(answer["code"], ErrorCode::Forbidden.name(), "{method} {rest}");
        }

        let signature = json!({ "html": "" });
        let refused = writer.put(&rig.path("/signature"), signature.clone()).await;
        has_reason(refused, ErrorCode::Forbidden, "permission_missing");
        rig.anna.put(&rig.path("/signature"), signature).await.is_ok();

        rig.change_mailbox(&rig.mailbox, |mailbox| mailbox.status = MailboxStatus::Suspended).await;
        for rest in &reading {
            rig.get(rest).await.is_ok();
        }

        for (method, rest) in &writing {
            let refused = rig.anna.send_json(method.clone(), &rig.path(rest), "{}").await;
            has_reason(refused, ErrorCode::Conflict, "mailbox_suspended");
        }
    }

    async fn a_mailbox_that_never_got_mail_has_its_standard_folders(store) {
        let rig = ApiRig::new(store).await;
        let mailbox = rig.open_mailbox(&rig.acme, ANNA, &[]).await;
        let anna = member_of(&rig, &mailbox, "anna", MailboxPermission::Read).await;
        let path = format!("{OWN_MAILBOXES}/{}/folders", ids::compact(mailbox.id));
        let folders = anna.get(&path).await.is_ok();
        let mut roles = texts_of(folders.items(), "role");
        roles.sort_unstable();
        assert_eq!(roles, ["archive", "drafts", "inbox", "sent", "spam", "trash"]);
    }

    async fn folders_are_created_renamed_and_removed(store) {
        let rig = MailRig::new(store).await;
        let created = rig.post("/folders", json!({ "name": "Khách hàng" })).await.is_created();
        let path = rig.path(&format!("/folders/{}", created.id()));
        assert_eq!(created.header("Location"), Some(path.as_str()));
        assert_eq!((created.string("name"), &created["role"]), ("Khách hàng", &Value::Null));
        has_reason(rig.post("/folders", json!({ "name": "khách hàng" })).await, ErrorCode::Conflict, "name_taken");
        rig.post("/folders", json!({ "name": "" })).await.is_invalid(&["name"]);
        let renamed = rig.anna.patch(&path, json!({ "name": "Clients" })).await.is_ok();
        assert_eq!((renamed.id(), renamed.string("name")), (created.id(), "Clients"));

        let message = rig.received(&letter("one", "first")).await;
        let move_there = json!({ "messageIds": [ids::compact(message.id)], "moveToFolderId": created.id() });
        rig.post("/messages/update", move_there).await.is_ok();
        rig.anna.delete(&path).await.has_no_content();
        assert_eq!(rig.mail(MailFolderRole::Trash).await[0].id, message.id, "its mail is in Trash");
        rig.anna.delete(&path).await.is_problem(ErrorCode::NotFound);
        let inbox = rig.path(&format!("/folders/{}", rig.folder(MailFolderRole::Inbox).await));
        has_reason(rig.anna.delete(&inbox).await, ErrorCode::Conflict, "protected_folder");
    }

    async fn only_trash_and_spam_can_be_emptied(store) {
        let rig = MailRig::new(store).await;
        for role in [MailFolderRole::Trash, MailFolderRole::Trash, MailFolderRole::Inbox] {
            rig.add_mail(&rig.mailbox, role, MailFlags::NONE, &letter("one", "first")).await;
        }

        let empty = async |role| rig.post(&format!("/folders/{}/empty", rig.folder(role).await), json!({})).await;
        assert_eq!(empty(MailFolderRole::Trash).await.is_ok().json, json!({ "deleted": 2, "hasMore": false }));
        has_reason(empty(MailFolderRole::Inbox).await, ErrorCode::Conflict, "not_trash_or_spam");
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 1);
    }

    async fn a_signature_is_kept_for_the_mailbox(store) {
        let rig = MailRig::new(store).await;
        let none = json!({ "html": "", "onNewMail": false, "onReplies": false });
        assert_eq!(rig.get("/signature").await.is_ok().json, none);
        let path = rig.path("/signature");
        let written = rig.anna.put(&path, json!({ "html": "<b>Anna</b>", "onReplies": false })).await.is_ok();
        let expected = json!({ "html": "<b>Anna</b>", "onNewMail": true, "onReplies": false });
        assert_eq!(written.json, expected);
        assert_eq!(rig.get("/signature").await.is_ok().json, expected);
        for html in [Value::Null, json!("x".repeat(50_001)), json!("a\0b")] {
            rig.anna.put(&path, json!({ "html": html })).await.is_invalid(&["html"]);
        }
    }

    async fn people_the_mailbox_wrote_to_are_offered_as_recipients(store) {
        let rig = MailRig::new(store).await;
        let message = json!({ "to": ["Lan Anh <lan@customer.example>", "bao@customer.example"], "text": "Hi" });
        rig.post("/send", message).await.is_accepted();
        let found = rig.get("/contacts?q=lan").await.is_ok();
        assert_eq!(found.items(), [json!({ "name": "Lan Anh", "address": LAN })]);
        assert_eq!(rig.get("/contacts").await.is_ok().items().len(), 2);
        assert_eq!(rig.get("/contacts?limit=1").await.is_ok().items().len(), 1);
        rig.get("/contacts?limit=51").await.is_invalid(&["limit"]);
    }

    async fn an_upload_is_kept_for_a_day(store) {
        let rig = MailRig::new(store).await;
        let send = async |query: &str, content_type: Option<&str>, body: &'static str| {
            let path = rig.path(&format!("/uploads{query}"));
            rig.anna.send(Method::POST, &path, content_type, Bytes::from_static(body.as_bytes())).await
        };
        let uploaded = send("?fileName=b%C3%A1o%20c%C3%A1o.pdf", Some("Application/PDF; x=y"), "%PDF").await;
        let uploaded = uploaded.is_created();
        let expected = json!({
            "id": uploaded.id(),
            "fileName": "báo cáo.pdf",
            "contentType": "application/pdf",
            "size": 4,
            "expiresAt": "2026-10-13T12:30:00.000Z",
        });
        assert_eq!(uploaded.json, expected);
        let unnamed_type = send("?fileName=x", Some("nonsense"), "x").await.is_created();
        assert_eq!(unnamed_type.string("contentType"), "application/octet-stream");
        send("", None, "x").await.is_invalid(&["fileName"]);
        send("?fileName=a%0Ab", None, "x").await.is_invalid(&["fileName"]);
        send("?fileName=x", None, "").await.is_invalid(&["$"]);

        let path = rig.path(&format!("/uploads/{}", uploaded.id()));
        assert_eq!(uploaded.header("Location"), Some(path.as_str()));
        rig.anna.delete(&path).await.has_no_content();
        rig.anna.delete(&path).await.is_problem(ErrorCode::NotFound);
    }

    async fn uploads_that_nobody_sends_do_not_fill_the_server(store) {
        let rig = MailRig::new(store).await;
        let waiting = MailUpload {
            mailbox_id: rig.mailbox.id,
            id: ids::new_id_at(rig.now()),
            file_name: "waiting.bin".to_owned(),
            content_type: "application/octet-stream".to_owned(),
            content: vec![b'x'; 199 * 1024 * 1024],
            created_at: rig.now(),
            expires_at: rig.now() + DAY,
        };
        rig.mail.add_upload(waiting).await.expect("the upload is kept");
        let body = Bytes::from(vec![b'x'; 2 * 1024 * 1024]);
        let path = rig.path("/uploads?fileName=big.bin");
        let refused = rig.anna.send(Method::POST, &path, None, body.clone()).await;
        has_reason(refused, ErrorCode::Conflict, "uploads_full");
        rig.clock.advance(DAY);
        let anna = rig.signed_in("anna").await;
        anna.send(Method::POST, &path, None, body).await.is_created();
        let too_large = Bytes::from(vec![b'x'; 25 * 1024 * 1024 + 1]);
        anna.send(Method::POST, &path, None, too_large).await.is_problem(ErrorCode::PayloadTooLarge);
    }
}
