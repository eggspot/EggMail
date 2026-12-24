use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::mailboxes::mail_content::{MailContent, Placement};
use eggmail_storage::records::{
    DashboardRole, MailDestination, MailFlags, MailFolderRole, MailMessageKind, MailboxPermission, MailboxStatus,
    NewMailMessage,
};
use eggmail_testkit::accelerated::scaled;
use eggmail_testkit::{LoopbackHttp, RawImapClient, http_response};

use crate::action_rig::eventually;
use crate::mail_app_rig::{ANNA, MailAppRig, SALES, letter, number_after};
use crate::stores::{MINUTE, only, together};
use crate::user_rig::PASSWORD;

const WRONG_PASSWORD: &str = "aaaa-aaaa-aaaa-aaaa-aaaa";
pub(crate) const FAILURES_BEFORE_A_LOCK: usize = 10;

impl MailAppRig {
    async fn fill_inbox(&self, count: usize) {
        let now = self.now();
        let texts: Vec<_> = (0..count).map(|number| letter(&format!("letter {number}"))).collect();
        for texts in texts.chunks(500) {
            let message = |text: &String| -> NewMailMessage {
                let placement = Placement {
                    destination: MailDestination::Role(MailFolderRole::Inbox),
                    kind: MailMessageKind::Received,
                    flags: MailFlags::NONE,
                    received_at: now,
                };
                MailContent::read(Bytes::from(text.clone())).for_mailbox(ids::new_id_at(now), &self.anna, placement)
            };
            self.server.mail.add(texts.iter().map(message).collect()).await.expect("the messages are stored");
        }
    }

    async fn used_bytes(&self) -> i64 {
        only(self.server.mail.usage(&[self.anna.id]).await.expect("the usage is readable")).used_bytes
    }

    async fn limit_to(&self, quota_bytes: i64) {
        self.change_mailbox(&self.anna, |anna| anna.quota_bytes = Some(quota_bytes)).await;
    }

    async fn fails_to_sign_in(&self, user_name: &str, password: &str) {
        let mut app = RawImapClient::connect(self.imap_address()).await;
        app.refused(&format!("LOGIN \"{user_name}\" \"{password}\""), "NO [AUTHENTICATIONFAILED]").await;
    }
}

on_both_stores! {
    async fn mail_is_read_with_an_app_password(store) {
        let rig = MailAppRig::start(store).await;
        rig.received("First").await;
        let without_dashes = rig.password.replace('-', "").to_uppercase();
        let sign_ins = [(ANNA, &rig.password), (SALES, &rig.password), ("Anna@Example.org", &without_dashes)];
        for (user_name, password) in sign_ins {
            let mut app = RawImapClient::signed_in(rig.imap_address(), user_name, password).await;
            let opened = app.ok("SELECT INBOX").await;
            assert!(opened.status.starts_with("OK [READ-WRITE]"), "{opened:?}");
            assert_eq!(opened.lines_with("* 1 EXISTS").len(), 1, "{opened:?}");
            let fetched = app.ok("FETCH 1 (FLAGS ENVELOPE BODY.PEEK[TEXT])").await;
            for part in ["FLAGS ()", "\"First\"", "\"Lan\" NIL \"lan\" \"customer.example\"", "about First\r\n"] {
                assert!(fetched.only().contains(part), "{part}: {fetched:?}");
            }
        }

        let user = rig.user("anna").await;
        let password = only(rig.config.app_passwords(user.id).await.expect("the app passwords are readable"));
        assert_eq!(password.last_used_at, Some(rig.now()));
    }

    async fn only_a_password_of_a_member_opens_the_mailbox(store) {
        let rig = MailAppRig::start(store).await;
        let stranger = rig.add_user("ben", DashboardRole::Member, Some(&rig.acme)).await;
        let of_a_stranger = rig.add_app_password(&stranger).await;
        for (user_name, password) in [
            (ANNA, WRONG_PASSWORD),
            (ANNA, PASSWORD),
            (ANNA, of_a_stranger.as_str()),
            ("anna", rig.password.as_str()),
            ("nobody@example.org", rig.password.as_str()),
        ] {
            rig.fails_to_sign_in(user_name, password).await;
        }
    }

    async fn the_standard_folders_say_what_they_are_for(store) {
        let rig = MailAppRig::start(store).await;
        rig.received("First").await;
        let mut app = rig.open_app().await;
        let folders = app.ok("LIST \"\" \"*\"").await;
        assert_eq!(folders.untagged.len(), 6, "{folders:?}");
        for purpose in ["\\Drafts", "\\Sent", "\\Archive", "\\Junk", "\\Trash"] {
            assert_eq!(folders.lines_with(purpose).len(), 1, "{purpose}: {folders:?}");
        }

        let status = app.ok("STATUS INBOX (MESSAGES UNSEEN)").await;
        assert_eq!(status.only(), "* STATUS \"INBOX\" (MESSAGES 1 UNSEEN 1)");
    }

    async fn two_apps_and_the_webmail_see_the_same_mailbox(store) {
        let rig = MailAppRig::start(store).await;
        for subject in ["First", "Second"] {
            rig.received(subject).await;
        }

        let (mut phone, mut laptop) = (rig.app_in("INBOX").await, rig.app_in("INBOX").await);
        phone.ok("STORE 1 +FLAGS (\\Seen $Forwarded Todo)").await;
        assert_eq!(laptop.ok("NOOP").await.only(), "* 1 FETCH (FLAGS (\\Seen $Forwarded todo))");
        let read = &rig.mail(MailFolderRole::Inbox).await[0];
        assert_eq!((read.flags, read.keywords.as_str()), (MailFlags::SEEN | MailFlags::FORWARDED, "todo"));
        assert_eq!(phone.ok("STORE 1 +FLAGS (\\Seen)").await.only(), "* 1 FETCH (FLAGS (\\Seen $Forwarded todo))");

        let moved = laptop.ok("MOVE 2 Archive").await;
        assert_eq!(moved.lines_with("COPYUID").len(), 1, "{moved:?}");
        assert_eq!(phone.ok("NOOP").await.untagged, ["* 2 EXPUNGE"]);
        assert_eq!(only(rig.mail(MailFolderRole::Archive).await).subject.as_deref(), Some("Second"));

        phone.ok("STORE 1 +FLAGS.SILENT (\\Deleted)").await;
        assert_eq!(phone.ok("EXPUNGE").await.untagged, ["* 1 EXPUNGE"]);
        assert_eq!(laptop.ok("NOOP").await.untagged, ["* 1 EXPUNGE"]);
        assert!(rig.mail(MailFolderRole::Inbox).await.is_empty());
    }

    async fn an_app_that_was_away_is_told_only_what_changed(store) {
        let rig = MailAppRig::start(store).await;
        for subject in ["First", "Second", "Third", "Fourth"] {
            rig.received(subject).await;
        }

        let mut laptop = rig.open_app().await;
        let opened = laptop.ok("SELECT INBOX (CONDSTORE)").await.untagged;
        let (validity, sequence) = (number_after(&opened, "[UIDVALIDITY"), number_after(&opened, "[HIGHESTMODSEQ"));
        laptop.ok("LOGOUT").await;

        let mut phone = rig.app_in("INBOX").await;
        phone.ok("UID STORE 4 +FLAGS.SILENT (\\Flagged)").await;
        phone.ok("UID MOVE 2 Trash").await;
        rig.received("Fifth").await;

        let mut laptop = rig.open_app().await;
        laptop.ok("ENABLE QRESYNC").await;
        let known = format!("SELECT INBOX (QRESYNC ({validity} {sequence} 1:4))");
        let caught_up = laptop.ok(&known).await;
        assert_eq!(caught_up.lines_with("VANISHED"), ["* VANISHED (EARLIER) 2"]);
        let changed = caught_up.lines_with(" FETCH ");
        assert_eq!(changed.len(), 1, "{caught_up:?}");
        assert!(changed[0].starts_with("* 3 FETCH (UID 4 FLAGS (\\Flagged) MODSEQ ("), "{caught_up:?}");
        assert_eq!(caught_up.lines_with("* 4 EXISTS").len(), 1, "{caught_up:?}");
    }

    async fn a_large_folder_opens_and_catches_up(store) {
        let rig = MailAppRig::start(store).await;
        let count = scaled(20_000);
        rig.fill_inbox(count).await;
        let mut app = rig.open_app().await;
        app.ok("ENABLE QRESYNC").await;
        let opened = app.ok("SELECT INBOX").await.untagged;
        assert!(opened.contains(&format!("* {count} EXISTS")), "{opened:?}");
        let (validity, sequence) = (number_after(&opened, "[UIDVALIDITY"), number_after(&opened, "[HIGHESTMODSEQ"));
        assert_eq!(app.ok("UID FETCH 1:* (FLAGS)").await.untagged.len(), count);
        let found = app.ok(&format!("UID SEARCH SUBJECT \"letter {}\"", count - 1)).await;
        assert_eq!(found.only(), format!("* SEARCH {count}"));

        app.ok(&format!("UID STORE {count} +FLAGS.SILENT (\\Seen)")).await;
        app.ok("UNSELECT").await;
        let again = app.ok(&format!("SELECT INBOX (QRESYNC ({validity} {sequence}))")).await;
        assert_eq!(again.lines_with(" FETCH ").len(), 1);
        assert!(again.untagged.len() < 20, "{}", again.untagged.len());
    }

    async fn folders_are_managed_from_an_app(store) {
        let rig = MailAppRig::start(store).await;
        let mut app = rig.open_app().await;
        app.ok("CREATE \"Kh&AOE-ch h&AOA-ng\"").await;
        app.ok("CREATE \"Kh&AOE-ch h&AOA-ng/H&AOA- N&Htk-i\"").await;
        let names = async || -> Vec<String> {
            let folders = rig.server.mail.folders(rig.anna.id).await.expect("the folders are readable");
            folders.into_iter().filter(|folder| folder.role == MailFolderRole::None).map(|folder| folder.name).collect()
        };
        assert_eq!(names().await, ["Khách hàng", "Khách hàng/Hà Nội"]);
        app.ok("RENAME \"Kh&AOE-ch h&AOA-ng\" Clients").await;
        assert_eq!(names().await, ["Clients", "Clients/Hà Nội"]);
        assert_eq!(app.ok("LIST \"\" \"Clients*\"").await.untagged.len(), 2);

        app.ok("UNSUBSCRIBE Clients").await;
        assert!(app.ok("LSUB \"\" Clients").await.untagged.is_empty());
        app.refused("CREATE Clients", "NO [ALREADYEXISTS]").await;
        app.refused("DELETE Clients", "NO [CANNOT]").await;
        app.refused("DELETE Nowhere", "NO [NONEXISTENT]").await;
        for protected in ["DELETE INBOX", "DELETE Trash", "RENAME Sent Posted"] {
            app.refused(protected, "NO [CANNOT]").await;
        }

        rig.received("First").await;
        app.ok("SELECT INBOX").await;
        app.ok("MOVE 1 \"Clients/H&AOA- N&Htk-i\"").await;
        app.ok("DELETE \"Clients/H&AOA- N&Htk-i\"").await;
        assert_eq!(only(rig.mail(MailFolderRole::Trash).await).subject.as_deref(), Some("First"));
    }

    async fn a_message_has_a_limited_number_of_keywords(store) {
        let rig = MailAppRig::start(store).await;
        rig.received("First").await;
        let mut app = rig.app_in("INBOX").await;
        let words = |range: std::ops::Range<usize>| -> String {
            range.map(|number| format!("word{number}")).collect::<Vec<_>>().join(" ")
        };
        app.ok(&format!("STORE 1 +FLAGS.SILENT ({})", words(0..50))).await;
        app.ok(&format!("STORE 1 +FLAGS.SILENT ({})", words(10..50))).await;
        app.refused("STORE 1 +FLAGS (word50)", "NO [LIMIT]").await;
        app.refused(&format!("STORE 1 FLAGS ({})", "x".repeat(101)), "NO [LIMIT]").await;
        let message = letter("too many");
        let refused = app.append("INBOX", &format!("({}) ", words(0..51)), &message).await;
        assert!(refused.status.starts_with("NO [LIMIT]"), "{refused:?}");
        let kept = only(rig.mail(MailFolderRole::Inbox).await);
        assert_eq!(kept.keywords.split(' ').count(), 50);
    }

    async fn a_full_mailbox_takes_nothing_more(store) {
        let rig = MailAppRig::start(store).await;
        rig.received("First").await;
        let mut app = rig.app_in("INBOX").await;
        let used = rig.used_bytes().await;
        rig.limit_to(used + 10).await;
        app.refused("COPY 1 Archive", "NO [OVERQUOTA]").await;
        let refused = app.append("Archive", "", &letter("Second")).await;
        assert!(refused.status.starts_with("NO [OVERQUOTA]"), "{refused:?}");
        assert!(rig.mail(MailFolderRole::Archive).await.is_empty());
        app.ok("MOVE 1 Archive").await;
        assert_eq!(rig.used_bytes().await, used);
    }

    async fn a_mailbox_of_a_full_tenant_takes_nothing_more(store) {
        let rig = MailAppRig::start(store).await;
        rig.received("First").await;
        let mut app = rig.app_in("INBOX").await;
        let used = rig.used_bytes().await;
        let tenant = rig.config.tenant(rig.anna.tenant_id).await.expect("the tenants are readable");
        rig.limit_tenant(&tenant.expect("the tenant is there"), used + 10).await;
        app.refused("COPY 1 Archive", "NO [OVERQUOTA]").await;
        assert_eq!(rig.used_bytes().await, used);
    }

    async fn a_copy_of_many_messages_is_kept_whole_or_not_at_all(store) {
        let rig = MailAppRig::start(store).await;
        rig.fill_inbox(1100).await;
        let used = rig.used_bytes().await;
        rig.limit_to(used + used * 1050 / 1100).await;
        let mut app = rig.app_in("INBOX").await;
        app.refused("COPY 1:* Archive", "NO [OVERQUOTA]").await;
        assert_eq!(rig.used_bytes().await, used);
        assert!(rig.mail(MailFolderRole::Archive).await.is_empty());
        rig.limit_to(used * 2).await;
        app.ok("COPY 1:* Archive").await;
        assert_eq!(rig.used_bytes().await, used * 2);
    }

    async fn somebody_who_may_only_read_changes_nothing(store) {
        let rig = MailAppRig::start(store).await;
        rig.received("First").await;
        let password = rig.password_of_member("reader", MailboxPermission::Read).await;
        let mut reader = RawImapClient::signed_in(rig.imap_address(), ANNA, &password).await;
        let mut anna = rig.open_app().await;
        rig.change_mailbox(&rig.anna, |anna| anna.status = MailboxStatus::Suspended).await;
        let mut suspended = rig.open_app().await;
        for app in [&mut reader, &mut suspended] {
            let opened = app.ok("SELECT INBOX").await;
            assert!(opened.status.starts_with("OK [READ-ONLY]"), "{opened:?}");
            assert!(app.ok("FETCH 1 BODY[TEXT]").await.only().contains("about First"));
            for command in ["STORE 1 +FLAGS (\\Seen)", "MOVE 1 Trash", "EXPUNGE", "CREATE Mine"] {
                app.refused(command, "NO").await;
            }

            let refused = app.append("INBOX", "", &letter("Second")).await;
            assert!(refused.status.starts_with("NO"), "{refused:?}");
        }

        assert_eq!(only(rig.mail(MailFolderRole::Inbox).await).flags, MailFlags::NONE);
        rig.pass(MINUTE);
        anna.refused("CREATE Mine", "NO [NOPERM]").await;
    }

    async fn a_deleted_app_password_ends_the_sessions_it_opened(store) {
        let rig = MailAppRig::start(store).await;
        let mut app = rig.app_in("INBOX").await;
        rig.revoke_app_passwords("anna").await;
        rig.pass(MINUTE);
        app.start("NOOP").await;
        let farewell = app.line().await;
        assert!(farewell.starts_with("* BYE"), "{farewell}");
        app.expect_close().await;
        rig.fails_to_sign_in(ANNA, &rig.password).await;
    }

    async fn guessing_locks_one_mailbox_for_one_address_only(store) {
        let rig = MailAppRig::start(store).await;
        let ben = rig.open_mailbox(&rig.acme, "ben@example.org", &[]).await;
        let user = rig.add_user("ben", DashboardRole::Member, Some(&rig.acme)).await;
        rig.permit(&user, &ben, MailboxPermission::Send).await;
        let password_of_ben = rig.add_app_password(&user).await;

        let attempts = (0..FAILURES_BEFORE_A_LOCK).map(|_| rig.fails_to_sign_in(ANNA, WRONG_PASSWORD));
        together(attempts).await;
        rig.fails_to_sign_in(ANNA, &rig.password).await;
        let (_client, reply) = rig.try_to_submit_as(ANNA, &rig.password).await;
        assert_eq!(reply.code(), 454, "{reply}");
        RawImapClient::signed_in(rig.imap_address(), "ben@example.org", &password_of_ben).await;

        rig.pass(20 * MINUTE);
        rig.open_app().await;
    }

    async fn nothing_changes_while_the_storage_is_switched(store) {
        let rig = MailAppRig::start(store).await;
        rig.received("First").await;
        let mut app = rig.app_in("INBOX").await;
        rig.runtime.mail_gate.close();
        assert!(app.ok("FETCH 1 BODY.PEEK[TEXT]").await.only().contains("about First"));
        let changes =
            ["STORE 1 +FLAGS (\\Flagged)", "COPY 1 Trash", "MOVE 1 Trash", "CREATE Mine", "UNSUBSCRIBE Sent"];
        for command in changes {
            app.refused(command, "NO [CANNOT]").await;
        }

        let refused = app.append("INBOX", "", &letter("Second")).await;
        assert!(refused.status.starts_with("NO [CANNOT]"), "{refused:?}");
        rig.runtime.mail_gate.open();
        app.ok("MOVE 1 Trash").await;
    }

    async fn new_mail_is_announced_to_a_waiting_app(store) {
        let rig = MailAppRig::start(store).await;
        let mut app = rig.app_in("INBOX").await;
        let tag = app.start("IDLE").await;
        assert!(app.line().await.starts_with('+'));
        rig.received("First").await;
        assert_eq!(app.line().await, "* 1 EXISTS");
        app.send("DONE\r\n").await;
        assert!(app.finish(&tag).await.is_ok());
    }

    async fn moving_mail_in_an_app_teaches_the_spam_filter(store) {
        let rspamd = LoopbackHttp::answering(http_response(200, "{\"success\":true}")).await;
        let url = rspamd.url("");
        let settings = [("SpamFilter:Rspamd:Url", url.as_str()), ("SpamFilter:Rspamd:LearnUrl", url.as_str())];
        let rig = MailAppRig::start_with(store, &settings).await;
        rig.received("Prize").await;
        let mut app = rig.app_in("INBOX").await;
        app.ok("MOVE 1 Spam").await;
        eventually("the filter has learned", async || rspamd.call_count() == 1).await;
        app.ok("SELECT Spam").await;
        app.ok("MOVE 1 INBOX").await;
        eventually("the filter has learned again", async || rspamd.call_count() == 2).await;
        let lines: Vec<_> = rspamd.calls().into_iter().map(|call| call.request_line).collect();
        assert!(lines[0].contains("/learnspam") && lines[1].contains("/learnham"), "{lines:?}");
    }

    async fn apps_are_told_when_the_server_stops(store) {
        let rig = MailAppRig::start(store).await;
        let mut app = rig.app_in("INBOX").await;
        let (farewell, ()) = tokio::join!(app.try_line(), rig.server.shut_down());
        let farewell = farewell.expect("a farewell");
        assert!(farewell.starts_with("* BYE"), "{farewell}");
    }
}
