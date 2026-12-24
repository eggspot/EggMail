use std::net::SocketAddr;
use std::time::Duration;

use eggmail_import::{
    Credentials, ImapError, ImapSecurity, ImapServer, ImapSource, ImapSourceOptions, MailState, SourceFolder,
};
use eggmail_testkit::{AccountFolder, AccountMessage, FakeMailAccount, LocalhostTls, ScriptedServer};
use rustls::version::{TLS12, TLS13};
use time::macros::datetime;
use tokio::time::timeout;

const LARGEST: u64 = 1000;
const LAN: Credentials<'_> = Credentials::Password { user_name: "lan", password: "secret" };

fn options() -> ImapSourceOptions {
    ImapSourceOptions {
        tls: LocalhostTls::shared().client_config(&[&TLS13, &TLS12]),
        max_message_bytes: LARGEST,
        time_limit: Duration::from_secs(20),
    }
}

async fn connected_to(address: SocketAddr, name: &str, security: ImapSecurity) -> Result<ImapSource, ImapError> {
    ImapSource::connect(ImapServer { name, addresses: &[address], security }, &options()).await
}

async fn signed_in(account: &FakeMailAccount) -> ImapSource {
    let mut source = connected_to(account.address, "localhost", ImapSecurity::Tls).await.expect("a connection");
    source.sign_in(LAN).await.expect("the password is right");
    source
}

fn letter(name: &str) -> String {
    format!("Message-ID: <{name}@example.com>\r\nSubject: {name}\r\n\r\ntext of {name}\r\n")
}

fn folder(name: &str, attributes: &str) -> AccountFolder {
    AccountFolder::new(name, attributes, Vec::new())
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_are_listed_with_their_use_and_readable_names() {
    let account = FakeMailAccount::start(vec![
        folder("INBOX", "\\HasNoChildren"),
        folder("[Gmail]", "\\Noselect \\HasChildren"),
        folder("[Gmail]/&ARAA4w- g&Hu0-i", "\\Sent"),
    ])
    .await;
    let folders = signed_in(&account).await.folders().await.expect("the folders");
    let expected = [("INBOX", "INBOX", "\\HasNoChildren"), ("[Gmail]/&ARAA4w- g&Hu0-i", "[Gmail]/Đã gửi", "\\Sent")];
    let expected = expected.map(|(id, name, attribute)| SourceFolder {
        id: id.to_owned(),
        name: name.to_owned(),
        attributes: vec![attribute.to_owned()],
    });
    assert_eq!(folders, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_are_found_described_and_read() {
    let messages = [3, 4, 9].map(|uid| AccountMessage::new(uid, "\\Seen $Forwarded", &letter(&uid.to_string())));
    let account = FakeMailAccount::start(vec![AccountFolder::new("INBOX", "", messages.to_vec())]).await;
    let mut source = signed_in(&account).await;
    assert_eq!(source.open("INBOX").await.expect("the folder").uid_validity, 1);
    for (after, expected) in [(0, &[3, 4, 9][..]), (3, &[4, 9]), (9, &[]), (u32::MAX, &[])] {
        assert_eq!(source.uids_after(after).await.expect("an answer"), expected, "{after}");
    }

    let details = source.details(&[3, 4, 9]).await.expect("the details");
    let [first, _, _] = &details[..] else { panic!("three messages: {details:?}") };
    assert_eq!((first.uid, first.size), (3, letter("3").len() as u64));
    assert_eq!(first.state, MailState { is_seen: true, is_forwarded: true, ..MailState::default() });
    assert_eq!(first.received_at, Some(datetime!(2019-03-05 12:34:56 UTC)));
    assert_eq!(first.header, "Message-ID: <3@example.com>\r\n\r\n");

    let read = source.messages(&[3, 9]).await.expect("the messages");
    assert_eq!(read, [(3, letter("3").into()), (9, letter("9").into())]);
    assert!(account.commands().iter().any(|command| command.starts_with("UID FETCH 3:4,9 (UID RFC822.SIZE")));
    source.sign_out().await;
    assert_eq!(account.commands().last().map(String::as_str), Some("LOGOUT"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_larger_than_it_claimed_is_skipped_and_the_next_one_read() {
    let large = AccountMessage { claimed_size: Some(10), ..AccountMessage::new(1, "", &"x".repeat(5000)) };
    let messages = vec![large, AccountMessage::new(2, "", &letter("small"))];
    let account = FakeMailAccount::start(vec![AccountFolder::new("INBOX", "", messages)]).await;
    let mut source = signed_in(&account).await;
    source.open("INBOX").await.expect("the folder");
    assert_eq!(source.messages(&[1, 2]).await.expect("an answer"), [(2, letter("small").into())]);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_way_to_sign_in_is_used_where_it_fits() {
    let utf8 = Credentials::Password { user_name: "lan", password: "mật khẩu" };
    let token = Credentials::AccessToken { user_name: "lan@example.com", token: "abc" };
    let oauth = "AUTHENTICATE XOAUTH2 dXNlcj1sYW5AZXhhbXBsZS5jb20BYXV0aD1CZWFyZXIgYWJjAQE=";
    let cases = [
        (LAN, "SASL-IR AUTH=PLAIN", "LOGIN \"lan\" \"secret\""),
        (LAN, "SASL-IR AUTH=PLAIN LOGINDISABLED", "AUTHENTICATE PLAIN AGxhbgBzZWNyZXQ="),
        (utf8, "SASL-IR AUTH=PLAIN", "AUTHENTICATE PLAIN AGxhbgBt4bqtdCBraOG6qXU="),
        (token, "SASL-IR AUTH=XOAUTH2", oauth),
    ];
    for (credentials, capabilities, expected) in cases {
        let account = FakeMailAccount::start(Vec::new()).await;
        account.offer(capabilities);
        account.accept_only(expected);
        let mut source = connected_to(account.address, "localhost", ImapSecurity::Tls).await.expect("a connection");
        source.sign_in(credentials).await.unwrap_or_else(|error| panic!("{expected}: {error}"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_password_is_told_apart_from_a_busy_server() {
    let cases = [
        ("NO [AUTHENTICATIONFAILED] Invalid credentials", true),
        ("NO Login failed", true),
        ("BAD what", true),
        ("NO [UNAVAILABLE] later", false),
        ("NO [ALERT] Too many simultaneous connections. (Failure)", false),
    ];
    for (refusal, is_lasting) in cases {
        let account = FakeMailAccount::start(Vec::new()).await;
        account.accept_only("nobody");
        account.refuse_with(refusal);
        let mut source = connected_to(account.address, "localhost", ImapSecurity::Tls).await.expect("a connection");
        let error = source.sign_in(LAN).await.expect_err("nobody signs in");
        assert_eq!(matches!(error, ImapError::SignInRefused(_)), is_lasting, "{refusal}: {error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_cannot_carry_another_command() {
    let account = FakeMailAccount::start(Vec::new()).await;
    let mut source = connected_to(account.address, "localhost", ImapSecurity::Tls).await.expect("a connection");
    for (user_name, password) in [("lan", "a\r\nx DELETE INBOX"), ("lan\n", "secret"), ("", "secret"), ("lan", "")] {
        let refused = source.sign_in(Credentials::Password { user_name, password }).await;
        assert!(matches!(refused, Err(ImapError::SignInRefused(_))));
    }

    assert_eq!(account.commands(), ["CAPABILITY"]);
    account.accept_only("LOGIN \"a\\\"b\" \"c\\\\d\"");
    source.sign_in(Credentials::Password { user_name: "a\"b", password: "c\\d" }).await.expect("quoted text arrives");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_secret_travels_unencrypted() {
    let account = FakeMailAccount::start_unencrypted(Vec::new()).await;
    let mut source = connected_to(account.address, "localhost", ImapSecurity::StartTls).await.expect("a connection");
    source.sign_in(LAN).await.expect("the password is right");

    account.offer("AUTH=PLAIN");
    let refused = connected_to(account.address, "localhost", ImapSecurity::StartTls).await;
    assert!(matches!(refused, Err(ImapError::NoEncryptionOffered)));

    let eager = ScriptedServer::start(|mut peer| async move {
        peer.send("* OK ready\r\n").await?;
        peer.answer("* CAPABILITY IMAP4rev1 STARTTLS\r\ne1 OK done\r\n").await?;
        peer.answer("e2 OK begin\r\n* CAPABILITY AUTH=PLAIN\r\n").await?;
        peer.wait_for_close().await
    })
    .await;
    let refused = connected_to(eager.address, "localhost", ImapSecurity::StartTls).await;
    assert!(matches!(refused, Err(ImapError::Unexpected(_))), "text before the encryption counts for nothing");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_another_name_is_not_trusted() {
    let account = FakeMailAccount::start(Vec::new()).await;
    let refused = connected_to(account.address, "mail.example.com", ImapSecurity::Tls).await;
    assert!(matches!(refused, Err(ImapError::NotSecure(_))));
    assert!(account.commands().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hostile_server_ends_the_import_not_this_one() {
    let greetings = [
        "* BYE go away\r\n",
        "hello\r\n",
        "* OK ready\r\n* {99999999999999}\r\n",
        "* OK ready\r\n+ more?\r\n",
        "* OK ready\r\nother OK done\r\n",
        "* OK ready\r\n* (((\r\n",
        "",
    ];
    for greeting in greetings {
        let server = ScriptedServer::start(move |mut peer| async move { peer.send(greeting).await }).await;
        let attempt = connected_to(server.address, "localhost", ImapSecurity::StartTls);
        let outcome = timeout(Duration::from_secs(60), attempt).await.expect("an end within a minute");
        assert!(outcome.is_err(), "{greeting:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_without_end_is_given_up_before_it_fills_the_memory() {
    let server = ScriptedServer::start(|mut peer| async move {
        peer.send("* OK ready\r\n").await?;
        let line = format!("* CAPABILITY{}\r\n", " a".repeat(200_000));
        while peer.send(&line).await.is_ok() {}
        Ok(())
    })
    .await;
    let attempt = connected_to(server.address, "localhost", ImapSecurity::StartTls);
    let outcome = timeout(Duration::from_secs(60), attempt).await.expect("an end within a minute");
    assert!(matches!(outcome, Err(ImapError::Unexpected("more than was asked for"))));
}
