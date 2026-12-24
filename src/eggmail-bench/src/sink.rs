use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eggmail_core::{AbortSignal, EmailAddress, NullLog, SystemClock};
use eggmail_smtp_protocol::{PlainCredentials, RcptParameters, Reply, replies};
use eggmail_smtp_server::{
    Envelope, ListenerMode, ListenerOptions, ListenerRole, Message, ServerOptions, Session, SessionHandler, SmtpServer,
    SmtpService,
};
use eggmail_testkit::LocalhostTls;
use tokio::time::{Instant, interval, sleep};

use crate::Result;
use crate::arguments::{Arguments, InvalidArguments};

const LISTENER: &str = "sink";
const HOST_NAME: &str = "sink.local";
const ACCEPTED: Reply = Reply::fixed(250, Some("2.0.0"), "OK");
const MEGABYTE: u64 = 1024 * 1024;
const NO_LIMIT: usize = 100_000;
const BETWEEN_PROGRESS_LINES: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct SinkOptions {
    pub address: IpAddr,
    pub port: u16,
    pub delay: Duration,
    pub max_message_bytes: u64,
    pub max_messages_per_session: usize,
    pub offers_tls: bool,
}

impl Default for SinkOptions {
    fn default() -> Self {
        Self {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            delay: Duration::ZERO,
            max_message_bytes: 25 * MEGABYTE,
            max_messages_per_session: usize::MAX,
            offers_tls: false,
        }
    }
}

impl SinkOptions {
    pub fn read(arguments: &mut Arguments) -> std::result::Result<Self, InvalidArguments> {
        let default = Self::default();
        Ok(Self {
            address: arguments.value_or("bind", default.address)?,
            port: arguments.value_or("port", 2525)?,
            delay: Duration::from_millis(arguments.value_or("delay-ms", 0)?),
            max_message_bytes: arguments.value_or("max-size-mb", 25)? * MEGABYTE,
            offers_tls: arguments.flag("tls")?,
            ..default
        })
    }
}

#[derive(Debug, Default)]
struct Received {
    messages: AtomicU64,
    recipients: AtomicU64,
}

pub struct Sink {
    server: SmtpServer,
    received: Arc<Received>,
}

impl Sink {
    pub fn start(options: &SinkOptions) -> Result<Self> {
        let mode = if options.offers_tls { ListenerMode::StartTls } else { ListenerMode::Plain };
        let listener = ListenerOptions {
            address: options.address,
            requires_auth: false,
            ..ListenerOptions::new(LISTENER, options.port, mode, ListenerRole::Bounce)
        };
        let server_options = ServerOptions {
            host_name: HOST_NAME.to_owned(),
            max_message_size: options.max_message_bytes,
            max_recipients: 1000,
            max_connections: NO_LIMIT,
            max_connections_per_network: NO_LIMIT,
            max_messages_per_session: options.max_messages_per_session,
            certificates: options.offers_tls.then(|| LocalhostTls::for_host(HOST_NAME).server_certificates()),
            listeners: vec![listener],
            ..ServerOptions::default()
        };
        let received = Arc::new(Received::default());
        let service = DiscardingService { received: Arc::clone(&received), delay: options.delay };
        let server = SmtpServer::start(server_options, service, Arc::new(SystemClock), Arc::new(NullLog))?;
        Ok(Self { server, received })
    }

    pub fn address(&self) -> SocketAddr {
        self.server.address_of(LISTENER).expect("the only listener")
    }

    pub fn messages(&self) -> u64 {
        self.received.messages.load(Ordering::Relaxed)
    }

    pub fn recipients(&self) -> u64 {
        self.received.recipients.load(Ordering::Relaxed)
    }

    pub async fn stop(self) {
        self.server.stop(Duration::from_secs(2)).await;
    }
}

pub async fn run(options: SinkOptions, stop: AbortSignal) -> Result<()> {
    let sink = Sink::start(&options)?;
    println!("sink listening on {} (delay {:?}, TLS {})", sink.address(), options.delay, options.offers_tls);
    stop.unless_requested(show_progress(&sink)).await;
    sink.stop().await;
    Ok(())
}

async fn show_progress(sink: &Sink) {
    let mut ticks = interval(BETWEEN_PROGRESS_LINES);
    let mut before = (Instant::now(), 0);
    loop {
        let at = ticks.tick().await;
        let messages = sink.messages();
        let rate = (messages - before.1) as f64 / (at - before.0).as_secs_f64().max(0.001);
        println!("total={messages} rate={rate:.0} messages/s");
        before = (at, messages);
    }
}

#[derive(Clone)]
struct DiscardingService {
    received: Arc<Received>,
    delay: Duration,
}

impl SmtpService for DiscardingService {
    type Handler = Self;

    async fn connect(&self, _session: &Session) -> std::result::Result<Self, Reply> {
        Ok(self.clone())
    }
}

impl SessionHandler for DiscardingService {
    async fn authenticate(
        &mut self,
        _session: &Session,
        _credentials: PlainCredentials,
    ) -> std::result::Result<String, Reply> {
        Err(replies::AUTH_FAILED)
    }

    async fn check_sender(&mut self, _session: &Session, _envelope: &Envelope) -> std::result::Result<(), Reply> {
        Ok(())
    }

    async fn check_recipient(
        &mut self,
        _session: &Session,
        _envelope: &Envelope,
        _recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> std::result::Result<(), Reply> {
        Ok(())
    }

    async fn receive(&mut self, _session: &Session, message: Message) -> Reply {
        if !self.delay.is_zero() {
            sleep(self.delay).await;
        }

        self.received.messages.fetch_add(1, Ordering::Relaxed);
        self.received.recipients.fetch_add(message.envelope.recipients.len() as u64, Ordering::Relaxed);
        ACCEPTED
    }
}
