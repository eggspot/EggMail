use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use eggmail_core::{EmailAddress, NullLog, SystemClock};
use eggmail_smtp_protocol::{ParsedReply, PlainCredentials, RcptParameters, Reply, parse_reply, replies};
use eggmail_smtp_server::{
    Envelope, ListenerMode, ListenerOptions, ListenerRole, Message, ServerOptions, Session, SessionHandler, SmtpServer,
    SmtpService,
};
use eggmail_testkit::LocalhostTls;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};

use crate::runtime::{panics_in_tasks, wait_for};

const OPEN: &str = "open";
const SUBMISSION: &str = "submission";
const STEP_TIMEOUT: Duration = Duration::from_secs(3);
const PATIENCE: Duration = Duration::from_secs(60);
const CONNECT_ATTEMPTS: usize = 600;
const PAUSE_BETWEEN_ATTEMPTS: Duration = Duration::from_millis(100);
const LARGEST_MESSAGE: u64 = 64 * 1024;
const MOST_CONNECTIONS: usize = 10_000;
const LONGEST_TRANSCRIPT: u64 = 8 * 1024 * 1024;
const SHOWN_BYTES: usize = 120;

static SERVER: LazyLock<SmtpServer> = LazyLock::new(|| wait_for(async { start_server() }));

struct AcceptingService;

struct AcceptingHandler;

impl SmtpService for AcceptingService {
    type Handler = AcceptingHandler;

    async fn connect(&self, _session: &Session) -> Result<AcceptingHandler, Reply> {
        Ok(AcceptingHandler)
    }
}

impl SessionHandler for AcceptingHandler {
    async fn authenticate(&mut self, _session: &Session, credentials: PlainCredentials) -> Result<String, Reply> {
        let is_known = credentials.user_name == "user" && credentials.password == "pass";
        if is_known { Ok(credentials.user_name) } else { Err(replies::AUTH_FAILED) }
    }

    async fn check_sender(&mut self, _session: &Session, _envelope: &Envelope) -> Result<(), Reply> {
        Ok(())
    }

    async fn check_recipient(
        &mut self,
        _session: &Session,
        _envelope: &Envelope,
        _recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        Ok(())
    }

    async fn receive(&mut self, _session: &Session, _message: Message) -> Reply {
        Reply::new(250, Some("2.0.0"), "Queued")
    }
}

fn start_server() -> SmtpServer {
    let listener = |name, mode, role| ListenerOptions {
        address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        ..ListenerOptions::new(name, 0, mode, role)
    };
    let options = ServerOptions {
        host_name: "mx.fuzz.test".to_owned(),
        max_message_size: LARGEST_MESSAGE,
        greeting_timeout: STEP_TIMEOUT,
        command_timeout: STEP_TIMEOUT,
        data_timeout: STEP_TIMEOUT,
        tls_handshake_timeout: STEP_TIMEOUT,
        auth_failure_delay: Duration::ZERO,
        max_connections: MOST_CONNECTIONS,
        max_connections_per_network: MOST_CONNECTIONS,
        certificates: Some(LocalhostTls::shared().server_certificates()),
        listeners: vec![
            listener(SUBMISSION, ListenerMode::StartTls, ListenerRole::Submission),
            listener(OPEN, ListenerMode::Plain, ListenerRole::Bounce),
        ],
        ..ServerOptions::default()
    };
    SmtpServer::start(options, AcceptingService, Arc::new(SystemClock), Arc::new(NullLog)).expect("a running server")
}

async fn connect(address: SocketAddr) -> TcpStream {
    for _ in 0..CONNECT_ATTEMPTS {
        if let Ok(stream) = TcpStream::connect(address).await {
            stream.set_zero_linger().expect("a socket option");
            return stream;
        }

        sleep(PAUSE_BETWEEN_ATTEMPTS).await;
    }

    panic!("no connection to the loopback address in {CONNECT_ATTEMPTS} attempts");
}

pub fn transcript(input: &[u8]) -> Vec<u8> {
    let (first, commands) = input.split_first().map_or((0, input), |(first, commands)| (*first, commands));
    let listener = if first & 1 == 1 { SUBMISSION } else { OPEN };
    let address = SERVER.address_of(listener).expect("a listener of the server");
    let exchange = async {
        let (receiver, mut sender) = connect(address).await.into_split();
        let sending = async {
            if sender.write_all(commands).await.is_ok() {
                let _ = sender.shutdown().await;
            }
        };
        let receiving = async {
            let mut received = Vec::new();
            let _ = receiver.take(LONGEST_TRANSCRIPT).read_to_end(&mut received).await;
            received
        };
        tokio::join!(sending, receiving).1
    };
    wait_for(async { timeout(PATIENCE, exchange).await }).expect("the server closes the connection when the client has")
}

pub(crate) fn run(input: &[u8]) {
    let transcript = transcript(input);
    assert!((transcript.len() as u64) < LONGEST_TRANSCRIPT, "a small input got more than 8 MiB in reply");
    check_replies(&transcript);
    assert_eq!(panics_in_tasks(), 0, "the server panicked, now or in an earlier session");
}

fn check_replies(transcript: &[u8]) {
    let mut rest = transcript;
    while let ParsedReply::Complete { reply, consumed } = next_reply(rest) {
        let starts_tls = reply.code() == 220 && reply.lines().any(|line| line.to_ascii_uppercase().contains("TLS"));
        if starts_tls {
            return;
        }

        rest = &rest[consumed..];
    }
}

fn next_reply(transcript: &[u8]) -> ParsedReply {
    let parsed = parse_reply(transcript);
    let shown = transcript[..transcript.len().min(SHOWN_BYTES)].escape_ascii();
    assert_ne!(parsed, ParsedReply::Invalid, "not an SMTP reply: {shown}");
    parsed
}
