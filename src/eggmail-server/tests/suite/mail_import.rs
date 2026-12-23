use std::ops::Deref;

use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::imports::MOST_FAILURES;
use eggmail_server::imports::connector::MailAccount;
use eggmail_server::imports::progress::{ImportProgress, ServerAddress};
use eggmail_storage::records::{
    DashboardRole, MailFlags, MailFolderRole, MailImport, MailImportSource, MailImportState, MailMessageKind,
    MailboxPermission,
};
use eggmail_testkit::{AccountFolder, AccountMessage, FakeMailAccount};
use serde_json::{Value, json};
use time::macros::datetime;

use crate::action_rig::eventually;
use crate::api_mail::{ANNA, LAN, MailRig, has_reason, letter, letter_with};
use crate::api_rig::{Answer, MAX_FAILED_SIGN_INS, text_of, with_settings};
use crate::mail_app_rig::{self, MailAppRig};
use crate::stores::{HOUR, SECOND, TestStore, only};

const REACHABLE: (&str, &str) = ("Import:AllowedNetworks", "127.0.0.0/8");
pub(crate) const LASTING_SESSIONS: [(&str, &str); 2] =
    [("Api:SessionLifetime", "60.00:00:00"), ("Api:SessionIdleTimeout", "60.00:00:00")];

struct ImportRig {
    mail: MailRig,
    account: FakeMailAccount,
}

impl Deref for ImportRig {
    type Target = MailRig;

    fn deref(&self) -> &MailRig {
        &self.mail
    }
}

impl ImportRig {
    async fn new(store: TestStore, folders: Vec<AccountFolder>) -> Self {
        Self::with(store, &[], folders).await
    }

    async fn with(
        store: TestStore,
        settings: &[(&'static str, &'static str)],
        folders: Vec<AccountFolder>,
    ) -> Self {
        let mail = MailRig::with(store, with_settings(&[&[REACHABLE][..], &LASTING_SESSIONS, settings].concat())).await;
        Self { mail, account: FakeMailAccount::start(folders).await }
    }

    fn request(&self) -> Value {
        account_at("localhost", self.account.address.port())
    }

    async fn started(&self) -> String {
        self.post("/imports", self.request()).await.is_created().id()
    }

    async fn work(&self) -> bool {
        self.server.api.imports.run_once("worker").await.expect("the state of the import is saved")
    }

    async fn state_of(&self, id: &str) -> Answer {
        self.get(&format!("/imports/{id}")).await.is_ok()
    }

    async fn change_state(&self, id: &str, action: &str) -> Answer {
        self.anna.post_nothing(&self.path(&format!("/imports/{id}/{action}"))).await
    }

    async fn is_not_possible(&self, id: &str, action: &str) {
        has_reason(self.change_state(id, action).await, ErrorCode::Conflict, "import_state");
    }

    async fn finished(&self) -> Answer {
        let id = self.started().await;
        assert!(self.work().await);
        let import = self.state_of(&id).await;
        assert_eq!(import["state"], "completed", "{import:?}");
        import
    }

    async fn may_only_read(&self) {
        self.permit(&self.user("anna").await, &self.mailbox, MailboxPermission::Read).await;
    }
}

fn account_at(host: &str, port: u16) -> Value {
    json!({ "source": "imap", "host": host, "port": port, "userName": "lan", "password": "secret" })
}

fn message(uid: u32, subject: &str) -> AccountMessage {
    AccountMessage::new(uid, "", &letter(subject, "text"))
}

fn inbox(messages: Vec<AccountMessage>) -> Vec<AccountFolder> {
    vec![AccountFolder::new("INBOX", "", messages)]
}

fn counts_of(import: &Answer) -> (i64, i64) {
    let count = |name: &str| import[name].as_i64().expect("a number");
    (count("copiedMessages"), count("skippedMessages"))
}

on_both_stores! {
    async fn an_account_is_copied_into_the_folders_it_belongs_in(store) {
        let to_lan = letter_with(&format!("From: {ANNA}\r\nTo: Lan <{LAN}>\r\n"), "answer", "text");
        let draft = letter_with(&format!("From: {ANNA}\r\n"), "draft", "text");
        let folders = vec![
            AccountFolder::new("[Gmail]/All Mail", "\\All", vec![message(1, "first"), message(2, "kept")]),
            AccountFolder::new("[Gmail]/Spam", "\\Junk", vec![message(1, "offer")]),
            AccountFolder::new("[Gmail]/Trash", "\\Trash", vec![message(1, "gone")]),
            AccountFolder::new("Customers/An Phat", "", vec![message(1, "order")]),
            AccountFolder::new("[Gmail]/Drafts", "\\Drafts", vec![AccountMessage::new(1, "\\Draft", &draft)]),
            AccountFolder::new("[Gmail]/Sent Mail", "\\Sent", vec![AccountMessage::new(1, "\\Seen", &to_lan)]),
            AccountFolder::new("INBOX", "", vec![
                AccountMessage::new(1, "\\Seen \\Flagged", &letter("first", "text")),
                AccountMessage::new(2, "\\Deleted", &letter("deleted", "text")),
            ]),
        ];
        let rig = ImportRig::new(store, folders).await;
        let import = rig.finished().await;
        let folder = |name: &str, role: Option<&str>, copied: i64, skipped: i64| {
            let folder = role.is_none().then_some(name);
            let total = copied + skipped;
            json!({
                "name": name, "role": role, "folder": folder,
                "total": total, "copied": copied, "skipped": skipped, "isDone": true,
            })
        };
        let expected = json!([
            folder("INBOX", Some("inbox"), 1, 1),
            folder("[Gmail]/Sent Mail", Some("sent"), 1, 0),
            folder("[Gmail]/Drafts", Some("drafts"), 1, 0),
            folder("Customers/An Phat", None, 1, 0),
            folder("[Gmail]/All Mail", Some("archive"), 1, 1),
        ]);
        assert_eq!(import["folders"], expected);
        assert_eq!((counts_of(&import), &import["totalMessages"]), ((5, 2), &json!(7)));
        assert_eq!((import.string("source"), import.string("name")), ("imap", "lan@localhost"));

        let first = only(rig.mail(MailFolderRole::Inbox).await);
        assert_eq!((first.kind, first.flags), (MailMessageKind::Imported, MailFlags::SEEN | MailFlags::FLAGGED));
        assert_eq!(first.received_at, datetime!(2019-03-05 12:34:56 UTC));
        assert_eq!(rig.mail_text(&first).await, letter("first", "text"));
        assert_eq!(only(rig.mail(MailFolderRole::Drafts).await).kind, MailMessageKind::Draft);
        assert_eq!(only(rig.mail(MailFolderRole::Archive).await).subject.as_deref(), Some("kept"));
        for role in [MailFolderRole::Spam, MailFolderRole::Trash] {
            assert!(rig.mail(role).await.is_empty());
        }

        let folders = rig.get("/folders").await.is_ok();
        assert!(folders.items().iter().any(|folder| folder["name"] == "Customers/An Phat"));
        let contacts = rig.get("/contacts?q=lan").await.is_ok();
        assert_eq!(text_of(&contacts.items()[0]["address"]), LAN);
        let downloads = rig.account.downloads();
        assert_eq!(downloads.len(), 5, "{downloads:?}");
    }

    async fn an_import_goes_on_where_a_broken_conversation_stopped(store) {
        let folders = vec![
            AccountFolder::new("INBOX", "", vec![message(1, "one"), message(2, "two")]),
            AccountFolder::new("Work", "", vec![message(1, "three"), message(2, "four")]),
        ];
        let rig = ImportRig::new(store, folders).await;
        let id = rig.started().await;
        assert_eq!(rig.state_of(&id).await["totalMessages"], Value::Null);
        rig.account.break_after(3);
        assert!(rig.work().await);
        let import = rig.state_of(&id).await;
        assert_eq!((import.string("state"), import.string("problem")), ("pending", "interrupted"));
        assert_eq!(import.string("nextTryAt"), "2026-10-12T12:30:15.000Z");
        assert_eq!(counts_of(&import), (2, 0));

        assert!(!rig.work().await);
        rig.pass(SECOND * 15);
        assert!(rig.work().await);
        let import = rig.state_of(&id).await;
        assert_eq!((import.string("state"), &import["problem"]), ("completed", &Value::Null));
        assert_eq!(counts_of(&import), (4, 0));
        assert_eq!(rig.account.downloads(), ["INBOX 1", "INBOX 2", "Work 1", "Work 2", "Work 1", "Work 2"]);
        assert!(!rig.work().await);
        let stored = only(rig.config.mail_imports(rig.mailbox.id).await.expect("the imports are readable"));
        assert_eq!(stored.connection_protected, None);
    }

    async fn one_message_the_account_cannot_deliver_holds_nothing_up(store) {
        let rig = ImportRig::new(store, inbox(vec![message(1, "broken"), message(2, "fine")])).await;
        let id = rig.started().await;
        for _ in 0..6 {
            rig.account.break_after(rig.account.downloads().len() + 1);
            assert!(rig.work().await);
            assert_eq!(rig.state_of(&id).await["state"], "pending");
            rig.pass(HOUR);
        }

        assert!(rig.work().await);
        let import = rig.state_of(&id).await;
        assert_eq!((import.string("state"), counts_of(&import)), ("completed", (1, 1)));
        assert_eq!(import["notCopied"], json!({ "leftOut": 0, "tooLarge": 0, "unreadable": 1 }));
        assert_eq!(only(rig.mail(MailFolderRole::Inbox).await).subject.as_deref(), Some("fine"));
    }

    async fn an_account_that_never_answers_is_given_up_after_many_days_of_trying(store) {
        let rig = ImportRig::new(store, inbox(vec![message(1, "one")])).await;
        let id = rig.started().await;
        rig.account.accept_only("nobody");
        rig.account.refuse_with("NO [UNAVAILABLE] later");
        let mut next_tries = Vec::new();
        for _ in 0..MOST_FAILURES {
            assert!(rig.work().await);
            next_tries.push(rig.state_of(&id).await.string("nextTryAt").to_owned());
            rig.pass(HOUR);
        }

        assert_eq!(next_tries[..2], ["2026-10-12T12:30:15.000Z", "2026-10-12T13:30:30.000Z"]);
        assert_eq!(next_tries[9], "2026-10-12T22:30:00.000Z");
        assert!(rig.work().await);
        let import = rig.state_of(&id).await;
        assert_eq!((import.string("state"), import.string("problem")), ("failed", "interrupted"));
        assert_eq!(import["nextTryAt"], Value::Null);
    }

    async fn a_changed_password_ends_the_import(store) {
        let rig = ImportRig::new(store, inbox(vec![message(1, "one")])).await;
        let id = rig.started().await;
        rig.account.accept_only("LOGIN \"lan\" \"changed\"");
        assert!(rig.work().await);
        let import = rig.state_of(&id).await;
        assert_eq!((import.string("state"), import.string("problem")), ("failed", "sign_in_refused"));
    }

    async fn a_full_mailbox_pauses_the_import_until_there_is_room(store) {
        let rig = ImportRig::new(store, inbox(vec![message(1, "one"), message(2, "two")])).await;
        let mailbox = rig.change_mailbox(&rig.mailbox, |mailbox| mailbox.quota_bytes = Some(150)).await;
        let id = rig.started().await;
        assert!(rig.work().await);
        let import = rig.state_of(&id).await;
        assert_eq!((import.string("state"), import.string("problem")), ("paused", "mailbox_full"));
        assert_eq!(counts_of(&import), (1, 0));
        assert!(!rig.work().await);

        rig.change_mailbox(&mailbox, |mailbox| mailbox.quota_bytes = None).await;
        assert_eq!(rig.change_state(&id, "resume").await.is_ok()["state"], "pending");
        assert!(rig.work().await);
        let import = rig.state_of(&id).await;
        assert_eq!((import.string("state"), counts_of(&import)), ("completed", (2, 0)));
        assert_eq!(rig.account.downloads(), ["INBOX 1", "INBOX 2", "INBOX 2"]);
    }

    async fn an_import_is_paused_resumed_and_cancelled(store) {
        let rig = ImportRig::new(store, inbox(vec![message(1, "one")])).await;
        let id = rig.started().await;
        rig.is_not_possible(&id, "resume").await;
        assert_eq!(rig.change_state(&id, "pause").await.is_ok()["state"], "paused");
        rig.is_not_possible(&id, "pause").await;
        assert!(!rig.work().await);
        rig.change_state(&id, "resume").await.is_ok();
        let import = rig.change_state(&id, "cancel").await.is_ok();
        assert_eq!((import.string("state"), import.string("finishedAt")), ("cancelled", "2026-10-12T12:30:00.000Z"));
        for action in ["pause", "resume", "cancel", "finish"] {
            rig.is_not_possible(&id, action).await;
        }

        assert!(!rig.work().await);
        let stored = only(rig.config.mail_imports(rig.mailbox.id).await.expect("the imports are readable"));
        assert_eq!(stored.connection_protected, None);
        assert!(rig.account.downloads().is_empty());
    }

    async fn an_import_that_runs_again_copies_only_what_is_new(store) {
        let rig = ImportRig::new(store, inbox(vec![message(1, "one"), message(2, "two")])).await;
        let id = rig.finished().await.id();
        let again = rig.path(&format!("/imports/{id}/run-again"));
        rig.account.change(|folders| folders[0].messages.push(message(3, "three")));
        rig.anna.post(&again, json!({})).await.is_invalid(&["password"]);
        let wrong = rig.anna.post(&again, json!({ "password": "wrong" })).await;
        has_reason(wrong, ErrorCode::Conflict, "sign_in_refused");
        let secret = json!({ "password": "secret" });
        let import = rig.anna.post(&again, secret.clone()).await.is_ok();
        assert_eq!((import.string("state"), &import["finishedAt"]), ("pending", &Value::Null));
        has_reason(rig.anna.post(&again, secret.clone()).await, ErrorCode::Conflict, "import_state");
        assert!(rig.work().await);
        assert_eq!(counts_of(&rig.state_of(&id).await), (3, 0));

        rig.account.change(|folders| folders[0].uid_validity = 2);
        rig.anna.post(&again, secret).await.is_ok();
        assert!(rig.work().await);
        assert_eq!(counts_of(&rig.state_of(&id).await), (0, 3));
        assert_eq!(rig.account.downloads(), ["INBOX 1", "INBOX 2", "INBOX 3"]);
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 3);
    }

    async fn messages_that_are_too_large_are_counted_and_left_behind(store) {
        let large = letter("large", &"x".repeat(5000));
        let hidden = AccountMessage { claimed_size: Some(100), ..AccountMessage::new(2, "", &large) };
        let messages = vec![AccountMessage::new(1, "", &large), hidden, message(3, "small")];
        let rig = ImportRig::with(store, &[("Smtp:MaxMessageSize", "2048")], inbox(messages)).await;
        let import = rig.finished().await;
        assert_eq!(counts_of(&import), (1, 2));
        assert_eq!(import["notCopied"], json!({ "leftOut": 0, "tooLarge": 1, "unreadable": 1 }));
        assert_eq!(rig.account.downloads(), ["INBOX 2", "INBOX 3"]);
    }

    async fn an_import_stops_when_its_person_may_no_longer_change_the_mailbox(store) {
        let rig = ImportRig::new(store, inbox(vec![message(1, "one")])).await;
        let id = rig.started().await;
        rig.may_only_read().await;
        assert!(rig.work().await);
        let import = rig.state_of(&id).await;
        assert_eq!((import.string("state"), import.string("problem")), ("failed", "mailbox_closed"));
        assert!(rig.account.downloads().is_empty());
        let refused = rig.post("/imports", rig.request()).await;
        has_reason(refused, ErrorCode::Forbidden, "permission_missing");
        assert_eq!(rig.get("/imports").await.is_ok().items().len(), 1);
    }

    async fn a_wrong_password_is_reported_at_once_and_cannot_be_guessed(store) {
        let rig = ImportRig::new(store, Vec::new()).await;
        let mut request = rig.request();
        request["password"] = "guess".into();
        for _ in 0..MAX_FAILED_SIGN_INS {
            has_reason(rig.post("/imports", request.clone()).await, ErrorCode::Conflict, "sign_in_refused");
        }

        let asked = rig.account.commands().len();
        rig.post("/imports", rig.request()).await.is_problem(ErrorCode::RateLimited);
        assert_eq!(rig.account.commands().len(), asked);
        assert!(rig.get("/imports").await.is_ok().items().is_empty());
        assert!(!rig.logged().iter().any(|line| line.contains("guess")));
    }

    async fn the_network_of_the_server_is_out_of_reach(store) {
        let rig = MailRig::new(store).await;
        let account = FakeMailAccount::start(Vec::new()).await;
        for (host, port) in
            [("localhost", account.address.port()), ("127.0.0.1", 993), ("10.0.0.1", 993), ("::1", 143)]
        {
            let refused = rig.post("/imports", account_at(host, port)).await;
            has_reason(refused, ErrorCode::Conflict, "address_refused");
        }

        assert!(account.commands().is_empty());
        let other_port = rig.post("/imports", account_at("192.0.2.1", 25)).await;
        has_reason(other_port, ErrorCode::Conflict, "address_refused");
    }

    async fn a_password_is_only_sent_over_an_encrypted_connection(store) {
        let rig = ImportRig::new(store, Vec::new()).await;
        let unencrypted = FakeMailAccount::start_unencrypted(inbox(vec![message(1, "one")])).await;
        let mut request = account_at("localhost", unencrypted.address.port());
        has_reason(rig.post("/imports", request.clone()).await, ErrorCode::Conflict, "not_secure");
        request["security"] = "starttls".into();
        unencrypted.offer("AUTH=PLAIN");
        has_reason(rig.post("/imports", request.clone()).await, ErrorCode::Conflict, "not_secure");
        assert!(!unencrypted.commands().iter().any(|command| command.contains("secret")));

        unencrypted.offer("AUTH=PLAIN STARTTLS");
        let id = rig.post("/imports", request).await.is_created().id();
        assert!(rig.work().await);
        assert_eq!(counts_of(&rig.state_of(&id).await), (1, 0));
    }

    async fn a_request_names_what_is_wrong_with_it(store) {
        let rig = ImportRig::new(store, Vec::new()).await;
        let account = rig.request();
        let with = |name: &str, value: Value| {
            let mut changed = account.clone();
            changed[name] = value;
            changed
        };
        for (request, fields) in [
            (json!({}), &["source"][..]),
            (json!({ "source": "microsoft" }), &["source"]),
            (json!({ "source": "imap" }), &["host", "userName", "password"]),
            (with("host", json!("mail example")), &["host"]),
            (with("security", json!("none")), &["security"]),
            (with("password", json!("a\r\nb")), &["password"]),
            (with("userName", json!(" ")), &["userName"]),
            (with("name", json!("My mail")), &["name"]),
            (json!({ "source": "file", "host": "localhost", "password": "a" }), &["host", "password"]),
            (json!({ "source": "file", "name": "" }), &["name"]),
        ] {
            rig.post("/imports", request).await.is_invalid(fields);
        }

        assert!(rig.account.commands().is_empty());
        let nobody = format!("/imports/{}", ids::compact(ids::new_id()));
        rig.get(&nobody).await.is_problem(ErrorCode::NotFound);
    }

    async fn a_mailbox_has_a_few_unfinished_imports_at_most(store) {
        let rig = ImportRig::new(store, Vec::new()).await;
        let first = rig.started().await;
        rig.started().await;
        rig.started().await;
        has_reason(rig.post("/imports", rig.request()).await, ErrorCode::Conflict, "too_many_imports");
        let files = rig.post("/imports", json!({ "source": "file" })).await;
        has_reason(files, ErrorCode::Conflict, "too_many_imports");
        rig.change_state(&first, "cancel").await.is_ok();
        rig.started().await;
        assert_eq!(rig.get("/imports").await.is_ok().items().len(), 4);
    }

    async fn importing_can_be_switched_off(store) {
        let rig = ImportRig::with(store, &[("Import:Enabled", "false")], Vec::new()).await;
        has_reason(rig.post("/imports", rig.request()).await, ErrorCode::Conflict, "import_disabled");
        assert_eq!(rig.anna.get("/api/v1/capabilities").await.is_ok()["mailImport"], Value::Null);
        assert!(rig.get("/imports").await.is_ok().items().is_empty());
    }

    async fn a_running_server_copies_the_mail_of_another_eggmail(store) {
        let rig = MailAppRig::start_with(store, &[REACHABLE]).await;
        rig.received("First").await;
        rig.received("Second").await;
        let ben = rig.open_mailbox(&rig.acme, "ben@example.org", &[]).await;
        let user = rig.add_user("ben", DashboardRole::Member, Some(&rig.acme)).await;
        rig.permit(&user, &ben, MailboxPermission::Send).await;
        let server = ServerAddress {
            host: "localhost".to_owned(),
            port: rig.imap_address().port(),
            starts_unencrypted: false,
            user_name: mail_app_rig::ANNA.to_owned(),
        };
        let account = MailAccount::Password { server: server.clone(), password: rig.password.clone() };
        let progress = ImportProgress { server: Some(server), ..ImportProgress::default() };
        let import = MailImport {
            id: ids::new_id_at(rig.now()),
            mailbox_id: ben.id,
            user_id: user.id,
            source: MailImportSource::Imap,
            state: MailImportState::Pending,
            source_name: mail_app_rig::ANNA.to_owned(),
            connection_protected: Some(rig.runtime.imports.protect(&account).expect("the account is protected")),
            progress_json: progress.to_json(),
            total_messages: 0,
            copied_messages: 0,
            skipped_messages: 0,
            last_error: None,
            created_at: rig.now(),
            finished_at: None,
        };
        rig.config.add_mail_import(&import, None).await.expect("the import is saved");
        eventually("the import is finished", async || {
            let import = only(rig.config.mail_imports(ben.id).await.expect("the imports are readable"));
            assert_ne!(import.state, MailImportState::Failed, "{import:?}");
            import.state == MailImportState::Completed
        })
        .await;
        let copied = rig.mail_in(&ben, MailFolderRole::Inbox).await;
        assert_eq!(copied.len(), 2);
        assert!(copied.iter().all(|message| message.kind == MailMessageKind::Imported));
    }
}
