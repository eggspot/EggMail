use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use eggmail_core::{NullLog, SystemClock};
use eggmail_imap_server::{ImapOptions, ImapServer, ImapService, SignInRefusal};
use eggmail_smtp_protocol::PlainCredentials;
use eggmail_testkit::{LocalhostTls, RawImapClient};

use crate::fake_mailbox::FakeMailbox;

pub(crate) const USER: &str = "anna@example.org";
pub(crate) const PASSWORD: &str = "abcd efgh";

struct FakeService {
    mailbox: FakeMailbox,
    attempts: Arc<AtomicUsize>,
}

impl ImapService for FakeService {
    type Mailbox = FakeMailbox;

    async fn sign_in(&self, _client: IpAddr, credentials: PlainCredentials) -> Result<FakeMailbox, SignInRefusal> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        match (credentials.user_name.as_str(), credentials.password.as_str()) {
            (USER, PASSWORD) => Ok(self.mailbox.clone()),
            ("blocked@example.org", _) => Err(SignInRefusal::TooManyAttempts),
            ("unlucky@example.org", _) => Err(SignInRefusal::Unavailable),
            _ => Err(SignInRefusal::WrongCredentials),
        }
    }
}

pub(crate) struct TestServer {
    pub(crate) server: ImapServer,
    pub(crate) mailbox: FakeMailbox,
    attempts: Arc<AtomicUsize>,
}

impl TestServer {
    pub(crate) fn start() -> Self {
        Self::with_options(|_| {})
    }

    pub(crate) fn with_options(change: impl FnOnce(&mut ImapOptions)) -> Self {
        let mut options = ImapOptions {
            host_name: "imap.test".to_owned(),
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            sign_in_failure_delay: Duration::ZERO,
            ..ImapOptions::new(0, LocalhostTls::shared().server_certificates())
        };
        change(&mut options);
        let mailbox = FakeMailbox::new();
        let attempts = Arc::new(AtomicUsize::new(0));
        let service = FakeService { mailbox: mailbox.clone(), attempts: Arc::clone(&attempts) };
        let server = ImapServer::start(options, service, Arc::new(SystemClock), Arc::new(NullLog))
            .expect("a running server");
        Self { server, mailbox, attempts }
    }

    pub(crate) fn address(&self) -> SocketAddr {
        self.server.address()
    }

    pub(crate) fn sign_in_attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    pub(crate) async fn connect(&self) -> RawImapClient {
        RawImapClient::connect(self.address()).await
    }

    pub(crate) async fn signed_in(&self) -> RawImapClient {
        RawImapClient::signed_in(self.address(), USER, PASSWORD).await
    }

    pub(crate) async fn opened(&self, folder: &str) -> RawImapClient {
        let mut client = self.signed_in().await;
        client.ok(&format!("SELECT \"{folder}\"")).await;
        client
    }

    pub(crate) async fn resyncing(&self, folder: &str) -> RawImapClient {
        let mut client = self.signed_in().await;
        client.ok("ENABLE QRESYNC").await;
        client.ok(&format!("SELECT \"{folder}\"")).await;
        client
    }
}

pub(crate) fn letter(subject: &str) -> String {
    format!(
        "From: Bob <bob@example.net>\r\nTo: anna@example.org\r\nSubject: {subject}\r\n\
         Date: Fri, 04 Dec 2026 23:59:00 +0000\r\nMessage-ID: <{subject}@example.net>\r\n\r\nAbout {subject}\r\n"
    )
}

pub(crate) fn with_letters(count: usize) -> TestServer {
    let server = TestServer::start();
    for number in 1..=count {
        server.mailbox.add("INBOX", &letter(&format!("m{number}")));
    }

    server
}
