use std::collections::HashSet;
use std::time::Duration;

use async_imap::extensions::idle::IdleResponse;
use async_imap::imap_proto::{BodyStructure, NameAttribute};
use async_imap::types::Fetch;
use async_imap::{Client, Session};
use eggmail_storage::records::{MailFlags, MailFolderRole};
use eggmail_testkit::RawImapClient;
use futures_util::TryStreamExt;
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

use crate::mail_app_rig::{ANNA, MailAppRig, letter};
use crate::stores::only;

type App = Session<TlsStream<TcpStream>>;

const PATIENCE: Duration = Duration::from_secs(30);
const WITH_AN_ATTACHMENT: &str = "From: \"Lan \\\"L\\\" Tran\" <lan@customer.example>\r\n\
    To: anna@example.org\r\nSubject: =?utf-8?B?SMOzYSDEkcahbg==?=\r\n\
    Message-ID: <attached@customer.example>\r\nMIME-Version: 1.0\r\n\
    Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
    --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee the file.\r\n\
    --b\r\nContent-Type: application/pdf; name=\"invoice.pdf\"\r\n\
    Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
    Content-Transfer-Encoding: base64\r\n\r\nJVBERi0=\r\n--b--\r\n";

impl MailAppRig {
    async fn library_app(&self) -> App {
        let stream = RawImapClient::connect(self.imap_address()).await.into_stream();
        let signed_in = Client::new(stream).login(ANNA, &self.password).await;
        signed_in.map_err(|(error, _)| error).expect("the app signs in")
    }
}

async fn fetched(app: &mut App, numbers: &str, query: &str) -> Vec<Fetch> {
    let answers = app.fetch(numbers, query).await.expect("the command is sent");
    answers.try_collect().await.expect("every message is understood")
}

fn text_of(value: Option<&[u8]>) -> &str {
    std::str::from_utf8(value.expect("a value")).expect("text")
}

on_both_stores! {
    async fn a_mail_library_of_others_understands_every_answer(store) {
        let rig = MailAppRig::start(store).await;
        rig.received("First").await;
        rig.received("Second").await;
        rig.add_mail(&rig.anna, MailFolderRole::Inbox, MailFlags::NONE, WITH_AN_ATTACHMENT).await;
        let mut app = rig.library_app().await;

        let folders: Vec<_> = app.list(None, Some("*")).await.expect("sent").try_collect().await.expect("a list");
        for (name, purpose) in [
            ("Drafts", NameAttribute::Drafts),
            ("Sent", NameAttribute::Sent),
            ("Archive", NameAttribute::Archive),
            ("Spam", NameAttribute::Junk),
            ("Trash", NameAttribute::Trash),
        ] {
            let folder = folders.iter().find(|folder| folder.name() == name).expect(name);
            assert!(folder.attributes().contains(&purpose), "{folder:?}");
        }

        let inbox = app.select_condstore("INBOX").await.expect("the folder opens");
        assert_eq!((inbox.exists, inbox.uid_next), (3, Some(4)), "{inbox:?}");
        assert!(inbox.uid_validity.is_some() && inbox.highest_modseq.is_some(), "{inbox:?}");

        let everything = "(UID FLAGS INTERNALDATE RFC822.SIZE ENVELOPE BODYSTRUCTURE BODY.PEEK[])";
        let mail = fetched(&mut app, "1:*", everything).await;
        assert_eq!(mail.iter().map(|message| message.uid).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
        for (message, text) in mail.iter().zip([letter("First"), letter("Second"), WITH_AN_ATTACHMENT.to_owned()]) {
            assert_eq!(text_of(message.body()), text);
            assert_eq!(message.size, u32::try_from(text.len()).ok());
            assert_eq!(message.flags().count(), 0);
            let received_at = message.internal_date().expect("the time of arrival");
            assert_eq!(received_at.timestamp(), rig.now().unix_timestamp());
        }

        let envelope = mail[2].envelope().expect("an envelope");
        assert_eq!(text_of(envelope.subject.as_deref()), "=?utf-8?B?SMOzYSDEkcahbg==?=");
        assert_eq!(text_of(envelope.message_id.as_deref()), "<attached@customer.example>");
        let sender = &envelope.from.as_ref().expect("a sender")[0];
        assert_eq!(text_of(sender.mailbox.as_deref()), "lan");
        assert_eq!(text_of(sender.host.as_deref()), "customer.example");
        let Some(BodyStructure::Multipart { bodies, .. }) = mail[2].bodystructure() else {
            panic!("not several parts: {:?}", mail[2].bodystructure());
        };
        assert!(matches!(bodies[0], BodyStructure::Text { .. }), "{bodies:?}");
        let BodyStructure::Basic { common, .. } = &bodies[1] else {
            panic!("not a file: {:?}", bodies[1]);
        };
        assert!(common.ty.ty.eq_ignore_ascii_case("application") && common.ty.subtype.eq_ignore_ascii_case("pdf"));
        assert!(common.disposition.as_ref().is_some_and(|kind| kind.ty.eq_ignore_ascii_case("attachment")));

        let found = app.uid_search("UNSEEN SUBJECT \"Second\"").await.expect("an answer");
        assert_eq!(found, HashSet::from([2]));
        app.logout().await.expect("a farewell");
    }

    async fn a_mail_library_of_others_files_mail(store) {
        let rig = MailAppRig::start(store).await;
        for subject in ["First", "Second", "Third"] {
            rig.received(subject).await;
        }

        let mut app = rig.library_app().await;
        app.select("INBOX").await.expect("the folder opens");
        let marked: Vec<_> =
            app.store("1", "+FLAGS (\\Seen \\Flagged)").await.expect("sent").try_collect().await.expect("answers");
        let flags: Vec<_> = only(marked).flags().map(|flag| format!("{flag:?}")).collect();
        assert_eq!(flags.len(), 2, "{flags:?}");
        app.uid_mv("2", "Archive").await.expect("the message moves");
        let marked: Vec<_> =
            app.uid_store("3", "+FLAGS.SILENT (\\Deleted)").await.expect("sent").try_collect().await.expect("answers");
        assert!(marked.is_empty(), "{marked:?}");
        let removed: Vec<_> = app.expunge().await.expect("sent").try_collect().await.expect("answers");
        assert_eq!(removed, [2]);

        app.create("Projects").await.expect("the folder is made");
        app.rename("Projects", "Old projects").await.expect("the folder is renamed");
        app.uid_copy("1", "Old projects").await.expect("the message is copied");
        assert_eq!(app.status("Old projects", "(MESSAGES UNSEEN)").await.expect("an answer").exists, 1);
        app.delete("Old projects").await.expect("the folder is deleted");
        app.append("Drafts", Some("(\\Draft \\Seen)"), None, letter("Fourth")).await.expect("the draft is kept");
        app.logout().await.expect("a farewell");

        let kept = only(rig.mail(MailFolderRole::Inbox).await);
        assert_eq!((kept.subject.as_deref(), kept.flags), (Some("First"), MailFlags::SEEN | MailFlags::FLAGGED));
        assert_eq!(only(rig.mail(MailFolderRole::Archive).await).subject.as_deref(), Some("Second"));
        let draft = only(rig.mail(MailFolderRole::Drafts).await);
        assert!(draft.flags.contains(MailFlags::DRAFT), "{draft:?}");
        assert_eq!(rig.mail_text(&draft).await, letter("Fourth"));
    }

    async fn a_mail_library_of_others_waits_for_new_mail(store) {
        let rig = MailAppRig::start(store).await;
        let mut app = rig.library_app().await;
        app.select("INBOX").await.expect("the folder opens");
        let mut waiting = app.idle();
        waiting.init().await.expect("the server waits with the app");
        let (news, _interrupt) = waiting.wait_with_timeout(PATIENCE);
        let (news, _) = tokio::join!(news, rig.received("First"));
        assert!(matches!(news, Ok(IdleResponse::NewData(_))), "{news:?}");
        let mut app = waiting.done().await.expect("the app stops waiting");
        let mail = fetched(&mut app, "1", "(FLAGS BODY.PEEK[TEXT])").await;
        assert_eq!(text_of(only(mail).text()), "about First\r\n");
    }
}
