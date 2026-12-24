use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use eggmail_core::SystemClock;
use eggmail_smtp_client::{
    ClientErrorKind, ClientOptions, Envelope, Outcome, SendReport, SmtpConnection, Stage, Target,
};
use eggmail_smtp_protocol::Reply;
use eggmail_testkit::LocalhostTls;
use eggmail_tls::{TlsRequirements, TrustStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::time::{sleep, timeout};

use crate::runtime::wait_for;

const STEP_TIMEOUT: Duration = Duration::from_secs(30);
const PATIENCE: Duration = Duration::from_secs(120);
const CONNECT_ATTEMPTS: usize = 600;
const PAUSE_BETWEEN_ATTEMPTS: Duration = Duration::from_millis(100);
const HOST_NAME: &str = "mx.example.net";
const MESSAGE: &[u8] = b"From: a@example.com\r\nTo: b@example.net\r\nSubject: fuzz\r\n\r\nline one\r\n.leading dot\r\n";

static LISTENER: LazyLock<Mutex<TcpListener>> = LazyLock::new(|| {
    Mutex::new(wait_for(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))).expect("a free port on the loopback address"))
});
static TRUST: LazyLock<TrustStore> = LazyLock::new(|| TrustStore::new(LocalhostTls::shared().trusted_roots()));

#[derive(Debug)]
pub enum Ending {
    Delivered,
    NotDelivered,
    GaveUp(ClientErrorKind),
}

#[derive(Debug)]
pub struct Conversation {
    pub ending: Ending,
    pub sent: Vec<u8>,
}

struct Scene<'a> {
    flags: u8,
    script: &'a [u8],
}

impl<'a> Scene<'a> {
    fn read(input: &'a [u8]) -> Self {
        let (flags, script) = input.split_first().map_or((0, input), |(flags, script)| (*flags, script));
        Self { flags, script }
    }

    fn has_flag(&self, bit: u8) -> bool {
        self.flags & bit != 0
    }

    fn options(&self) -> ClientOptions {
        ClientOptions {
            host_name: "client.example.com".to_owned(),
            connect_timeout: STEP_TIMEOUT,
            tls_handshake_timeout: STEP_TIMEOUT,
            greeting_timeout: STEP_TIMEOUT,
            command_timeout: STEP_TIMEOUT,
            data_start_timeout: STEP_TIMEOUT,
            data_block_timeout: STEP_TIMEOUT,
            end_of_data_timeout: STEP_TIMEOUT,
            transaction_timeout: 16 * STEP_TIMEOUT,
            slowest_bytes_per_second: 1024,
            uses_pipelining: !self.has_flag(1),
            prefers_chunking: self.has_flag(2),
            chunk_size: 16,
        }
    }

    fn encryption(&self) -> TlsRequirements {
        match (self.has_flag(4), self.has_flag(8)) {
            (true, true) => TlsRequirements::encrypted(HOST_NAME),
            (true, false) => TlsRequirements::opportunistic(HOST_NAME),
            (false, _) => TlsRequirements::disabled(HOST_NAME),
        }
    }

    fn envelope(&self) -> Envelope {
        let address = |text: &str| text.parse().expect("an address");
        Envelope {
            sender: address("a@example.com"),
            recipients: vec![address("b@example.net"), address("c@example.net")],
            needs_smtp_utf8: self.has_flag(16),
            has_eight_bit_content: self.has_flag(32),
        }
    }

    async fn play_the_server(&self, listener: &TcpListener) -> Vec<u8> {
        let (mut stream, _) = listener.accept().await.expect("a connection of the client");
        stream.set_zero_linger().expect("a socket option");
        let mut received = Vec::new();
        if stream.write_all(self.script).await.is_ok() && stream.shutdown().await.is_ok() {
            let _ = stream.read_to_end(&mut received).await;
        }

        received
    }

    async fn play_the_client(&self, server: SocketAddr) -> Ending {
        let options = Arc::new(self.options());
        let target = Target::new(server, self.encryption());
        for _ in 0..CONNECT_ATTEMPTS {
            let connected =
                SmtpConnection::connect(target.clone(), Arc::clone(&options), &TRUST, Arc::new(SystemClock)).await;
            match connected {
                Ok(connection) => return self.send_over(connection).await,
                Err(error) if error.stage == Stage::Connect => sleep(PAUSE_BETWEEN_ATTEMPTS).await,
                Err(error) => return Ending::GaveUp(error.kind),
            }
        }

        panic!("no connection to the loopback address in {CONNECT_ATTEMPTS} attempts");
    }

    async fn send_over(&self, mut connection: SmtpConnection) -> Ending {
        let envelope = self.envelope();
        let report = match connection.send(&envelope, MESSAGE).await {
            Ok(report) => report,
            Err(error) => return Ending::GaveUp(error.kind),
        };
        check(&report, &envelope, connection.end_of_data_started());
        if connection.is_reusable() {
            connection.quit().await;
        }

        if report.is_delivered() { Ending::Delivered } else { Ending::NotDelivered }
    }
}

fn check(report: &SendReport, envelope: &Envelope, was_message_sent: bool) {
    assert!(report.recipients.len() <= envelope.recipients.len(), "more answers than recipients");
    if report.is_delivered() {
        assert!(report.recipients.iter().any(|recipient| recipient.is_accepted()), "delivered to nobody");
        assert!(was_message_sent, "delivered without sending the message");
    }

    report.recipients.iter().for_each(|recipient| check_reply(&recipient.reply));
    if let Outcome::SenderRefused(reply) | Outcome::DataRefused(reply) | Outcome::Answered(reply) = &report.outcome {
        check_reply(reply);
    }
}

fn check_reply(reply: &Reply) {
    assert!((200..=599).contains(&reply.code()), "reply code {}", reply.code());
    assert!(!reply.lines().any(|line| line.contains(['\r', '\n'])), "a line ending inside a reply line");
}

pub fn converse(input: &[u8]) -> Conversation {
    let listener = LazyLock::force(&LISTENER);
    let scene = Scene::read(input);
    let exchange = async {
        let listener = listener.lock().await;
        let server = listener.local_addr().expect("the address of the listener");
        tokio::join!(scene.play_the_server(&listener), scene.play_the_client(server))
    };
    let (sent, ending) =
        wait_for(async { timeout(PATIENCE, exchange).await }).expect("the client ends when the server has");
    Conversation { ending, sent }
}

pub(crate) fn run(input: &[u8]) {
    let conversation = converse(input);
    if let Ending::GaveUp(ClientErrorKind::TimedOut) = conversation.ending {
        panic!("the client waited for a server that had closed its side");
    }
}
