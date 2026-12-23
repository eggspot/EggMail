use std::future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustls::ServerConfig;
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::server::ResolvesServerCert;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use crate::remote_server::Gate;

const TIME_TO_HANG_UP: Duration = Duration::from_secs(10);

type Script = Arc<dyn Fn(Moment<'_>) -> Option<HostAnswer> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment<'a> {
    Greeting,
    Command(&'a str),
    Sender { address: &'a str, parameters: &'a [String] },
    Recipient(&'a str),
    Data,
    EndOfData,
}

#[derive(Clone)]
enum Step {
    Say(Vec<u8>),
    Trickle(Vec<u8>),
    WaitFor(Arc<Gate>),
    StaySilent,
    Close,
    Reset,
}

#[derive(Clone)]
pub struct HostAnswer {
    steps: Vec<Step>,
    keeps_message: bool,
}

impl HostAnswer {
    pub fn reply(line: &str) -> Self {
        Self::raw(&format!("{line}\r\n"))
    }

    pub fn lines(code: u16, lines: &[String]) -> Self {
        let last = lines.len() - 1;
        let write = |(index, line): (usize, &String)| {
            let separator = if index == last { ' ' } else { '-' };
            format!("{code}{separator}{line}\r\n")
        };
        Self::raw(&lines.iter().enumerate().map(write).collect::<String>())
    }

    pub fn raw(text: &str) -> Self {
        Self::of(Step::Say(text.as_bytes().to_vec()))
    }

    pub fn trickled(text: &str) -> Self {
        Self::of(Step::Trickle(text.as_bytes().to_vec()))
    }

    pub fn silence() -> Self {
        Self::of(Step::StaySilent)
    }

    pub fn close() -> Self {
        Self::of(Step::Close)
    }

    pub fn reset() -> Self {
        Self::of(Step::Reset)
    }

    pub fn then(mut self, next: Self) -> Self {
        self.steps.extend(next.steps);
        self
    }

    pub fn behind(self, gate: &Arc<Gate>) -> Self {
        Self::of(Step::WaitFor(Arc::clone(gate))).then(self)
    }

    pub fn keeping_the_message(self) -> Self {
        Self { keeps_message: true, ..self }
    }

    fn of(step: Step) -> Self {
        Self { steps: vec![step], keeps_message: false }
    }

    fn starts_with(&self, digit: u8) -> bool {
        let said = self.steps.iter().find_map(|step| match step {
            Step::Say(text) | Step::Trickle(text) => text.first(),
            _ => None,
        });
        said == Some(&digit)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartTlsConduct {
    #[default]
    Upgrades,
    Refuses,
    ClosesAfterItsReply,
    AnswersInPlaintext,
    LeavesDuringTheHandshake,
    SendsDataBehindItsReply,
}

#[derive(Clone)]
pub struct HostBehaviour {
    pub understands_ehlo: bool,
    pub extensions: Vec<String>,
    pub certificates: Option<Arc<dyn ResolvesServerCert>>,
    pub start_tls: StartTlsConduct,
    pub size_limit: Option<usize>,
    pub max_recipients: Option<usize>,
    pub max_messages_per_connection: Option<usize>,
    pub max_connections: Option<usize>,
}

impl Default for HostBehaviour {
    fn default() -> Self {
        let extensions = ["PIPELINING", "SIZE 10240000", "ENHANCEDSTATUSCODES", "8BITMIME", "SMTPUTF8", "CHUNKING"];
        Self {
            understands_ehlo: true,
            extensions: extensions.map(str::to_owned).to_vec(),
            certificates: None,
            start_tls: StartTlsConduct::default(),
            size_limit: None,
            max_recipients: None,
            max_messages_per_connection: None,
            max_connections: None,
        }
    }
}

impl HostBehaviour {
    pub fn with_certificates(certificates: Arc<dyn ResolvesServerCert>) -> Self {
        Self { certificates: Some(certificates), ..Self::default() }
    }

    pub fn offering(mut self, extension: &str) -> Self {
        self = self.without(extension.split(' ').next().unwrap_or(extension));
        self.extensions.push(extension.to_owned());
        self
    }

    pub fn without(mut self, keyword: &str) -> Self {
        self.extensions.retain(|extension| extension.split(' ').next() != Some(keyword));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedMessage {
    pub sender: String,
    pub recipients: Vec<String>,
    pub parameters: Vec<String>,
    pub body: Vec<u8>,
    pub is_encrypted: bool,
    pub is_chunked: bool,
}

impl HostedMessage {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldConversation {
    pub commands: Vec<String>,
    pub pipelined_commands: usize,
}

impl HeldConversation {
    pub fn verbs(&self) -> Vec<&str> {
        self.commands.iter().map(|command| command.split(' ').next().unwrap_or_default()).collect()
    }
}

struct State {
    behaviour: HostBehaviour,
    script: Option<Script>,
    messages: Vec<HostedMessage>,
    conversations: Vec<HeldConversation>,
    connections: Vec<AbortHandle>,
    most_open_connections: usize,
}

struct Shared {
    name: String,
    state: Mutex<State>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct FakeMailHost {
    pub address: SocketAddr,
    shared: Arc<Shared>,
    accept_loop: JoinHandle<()>,
}

impl FakeMailHost {
    pub async fn start(name: &str, behaviour: HostBehaviour) -> Self {
        Self::start_at(Ipv4Addr::LOCALHOST.into(), name, behaviour).await
    }

    pub async fn start_at(address: IpAddr, name: &str, behaviour: HostBehaviour) -> Self {
        let listener = TcpListener::bind((address, 0)).await.expect("a free port");
        let state = State {
            behaviour,
            script: None,
            messages: Vec::new(),
            conversations: Vec::new(),
            connections: Vec::new(),
            most_open_connections: 0,
        };
        let shared = Arc::new(Shared { name: name.to_owned(), state: Mutex::new(state) });
        let address = listener.local_addr().expect("a bound address");
        let accept_loop = tokio::spawn(accept(listener, Arc::clone(&shared)));
        Self { address, shared, accept_loop }
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    pub fn answer_with(&self, script: impl Fn(Moment<'_>) -> Option<HostAnswer> + Send + Sync + 'static) {
        self.shared.lock().script = Some(Arc::new(script));
    }

    pub fn answer_normally(&self) {
        self.shared.lock().script = None;
    }

    pub fn change(&self, change: impl FnOnce(&mut HostBehaviour)) {
        change(&mut self.shared.lock().behaviour);
    }

    pub fn drop_connections(&self) {
        self.shared.lock().connections.iter().for_each(AbortHandle::abort);
    }

    pub fn messages(&self) -> Vec<HostedMessage> {
        self.shared.lock().messages.clone()
    }

    pub fn only_message(&self) -> HostedMessage {
        let mut messages = self.messages();
        assert_eq!(messages.len(), 1, "{messages:?}");
        messages.remove(0)
    }

    pub fn conversations(&self) -> Vec<HeldConversation> {
        self.shared.lock().conversations.clone()
    }

    pub fn only_conversation(&self) -> HeldConversation {
        let mut conversations = self.conversations();
        assert_eq!(conversations.len(), 1, "{conversations:?}");
        conversations.remove(0)
    }

    pub fn connection_count(&self) -> usize {
        self.shared.lock().conversations.len()
    }

    pub fn most_open_connections(&self) -> usize {
        self.shared.lock().most_open_connections
    }
}

impl Drop for FakeMailHost {
    fn drop(&mut self) {
        self.accept_loop.abort();
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    let mut connections = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        while connections.try_join_next().is_some() {}
        let mut state = shared.lock();
        let conversation = Conversation {
            shared: Arc::clone(&shared),
            index: state.conversations.len(),
            wire: Wire::Plain(stream),
            unread: Vec::new(),
            transaction: Transaction::default(),
            accepted_messages: 0,
        };
        state.conversations.push(HeldConversation::default());
        let open_connections = connections.len() + 1;
        state.most_open_connections = state.most_open_connections.max(open_connections);
        state.connections.push(connections.spawn(async move {
            let _ = conversation.hold(open_connections).await;
        }));
    }
}

trait Duplex: AsyncRead + AsyncWrite + Send + Unpin {}

impl<S: AsyncRead + AsyncWrite + Send + Unpin> Duplex for S {}

enum Wire {
    Plain(TcpStream),
    Encrypted(Box<TlsStream<TcpStream>>),
    Closed,
}

impl Wire {
    fn stream(&mut self) -> io::Result<&mut dyn Duplex> {
        match self {
            Self::Plain(stream) => Ok(stream),
            Self::Encrypted(stream) => Ok(stream.as_mut()),
            Self::Closed => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    fn reset(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.set_zero_linger(),
            Self::Encrypted(stream) => stream.get_ref().0.set_zero_linger(),
            Self::Closed => Ok(()),
        }
    }
}

#[derive(Default)]
struct Transaction {
    sender: Option<String>,
    parameters: Vec<String>,
    recipients: Vec<String>,
    chunks: Vec<u8>,
}

struct Conversation {
    shared: Arc<Shared>,
    index: usize,
    wire: Wire,
    unread: Vec<u8>,
    transaction: Transaction,
    accepted_messages: usize,
}

impl Conversation {
    async fn hold(mut self, open_connections: usize) -> io::Result<()> {
        if self.behaviour().max_connections.is_some_and(|max| open_connections > max) {
            return self.leave_with("421 4.7.0 Too many connections from your IP address, try again later").await;
        }

        let greeting = HostAnswer::reply(&format!("220 {} ESMTP ready", self.shared.name));
        self.answer(Moment::Greeting, greeting).await?;
        loop {
            let line = self.read_line().await?;
            let line = String::from_utf8_lossy(&line).trim_end().to_owned();
            self.record(&line);
            self.obey(&line).await?;
        }
    }

    async fn obey(&mut self, line: &str) -> io::Result<()> {
        if let Some(answer) = self.scripted(Moment::Command(line)) {
            return self.perform(answer).await;
        }

        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        match verb.to_ascii_uppercase().as_str() {
            "EHLO" => self.greet_back().await,
            "STARTTLS" => self.start_tls().await,
            "MAIL" => self.take_sender(rest).await,
            "RCPT" => self.take_recipient(rest).await,
            "DATA" => self.take_data().await,
            "BDAT" => self.take_chunk(rest).await,
            "HELO" | "RSET" => {
                self.transaction = Transaction::default();
                self.say("250 2.0.0 Ok").await
            }
            "NOOP" => self.say("250 2.0.0 Ok").await,
            "QUIT" => self.leave_with("221 2.0.0 closing connection").await,
            _ => self.say("502 5.5.2 Error: command not recognized").await,
        }
    }

    async fn greet_back(&mut self) -> io::Result<()> {
        self.transaction = Transaction::default();
        let behaviour = self.behaviour();
        if !behaviour.understands_ehlo {
            return self.say("500 5.5.1 Error: unknown command").await;
        }

        let mut lines = vec![self.shared.name.clone()];
        lines.extend(behaviour.extensions);
        if behaviour.certificates.is_some() && matches!(self.wire, Wire::Plain(_)) {
            lines.push("STARTTLS".to_owned());
        }

        self.perform(HostAnswer::lines(250, &lines)).await
    }

    async fn start_tls(&mut self) -> io::Result<()> {
        const READY: &str = "220 2.0.0 Ready to start TLS";
        let HostBehaviour { certificates, start_tls, .. } = self.behaviour();
        let Some(certificates) = certificates.filter(|_| matches!(self.wire, Wire::Plain(_))) else {
            return self.say("503 5.5.1 Error: TLS not available").await;
        };
        match start_tls {
            StartTlsConduct::Upgrades => {
                self.say(READY).await?;
                self.encrypt(certificates).await
            }
            StartTlsConduct::Refuses => self.say("454 4.7.0 TLS not available due to temporary reason").await,
            StartTlsConduct::ClosesAfterItsReply => self.leave_with(READY).await,
            StartTlsConduct::AnswersInPlaintext => {
                self.say(READY).await?;
                self.leave_with("SSH-2.0-this is not a TLS server").await
            }
            StartTlsConduct::LeavesDuringTheHandshake => {
                self.say(READY).await?;
                self.read_more().await?;
                Err(io::ErrorKind::ConnectionAborted.into())
            }
            StartTlsConduct::SendsDataBehindItsReply => {
                self.leave_with(&format!("{READY}\r\n250 2.0.0 injected before the handshake")).await
            }
        }
    }

    async fn encrypt(&mut self, certificates: Arc<dyn ResolvesServerCert>) -> io::Result<()> {
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .expect("supported protocol versions")
            .with_no_client_auth()
            .with_cert_resolver(certificates);
        let Wire::Plain(stream) = std::mem::replace(&mut self.wire, Wire::Closed) else {
            return Err(io::ErrorKind::NotConnected.into());
        };
        let encrypted = TlsAcceptor::from(Arc::new(config)).accept(stream).await?;
        self.wire = Wire::Encrypted(Box::new(encrypted));
        self.unread.clear();
        Ok(())
    }

    async fn take_sender(&mut self, rest: &str) -> io::Result<()> {
        let behaviour = self.behaviour();
        if behaviour.max_messages_per_connection.is_some_and(|max| self.accepted_messages >= max) {
            return self.leave_with("421 4.7.0 Too many messages on this connection, closing").await;
        }

        let (address, parameters) = path_and_parameters(rest);
        let declared_size = parameters.iter().find_map(|parameter| parameter.strip_prefix("SIZE=")?.parse().ok());
        if behaviour.size_limit.zip(declared_size).is_some_and(|(limit, size): (usize, usize)| size > limit) {
            return self.say("552 5.3.4 Message size exceeds fixed maximum message size").await;
        }

        let moment = Moment::Sender { address: &address, parameters: &parameters };
        let answer = self.scripted(moment).unwrap_or_else(|| HostAnswer::reply("250 2.1.0 Ok"));
        if answer.starts_with(b'2') {
            self.transaction = Transaction { sender: Some(address), parameters, ..Transaction::default() };
        }

        self.perform(answer).await
    }

    async fn take_recipient(&mut self, rest: &str) -> io::Result<()> {
        if self.transaction.sender.is_none() {
            return self.say("503 5.5.1 Error: need MAIL command").await;
        }

        if self.behaviour().max_recipients.is_some_and(|max| self.transaction.recipients.len() >= max) {
            return self.say("452 4.5.3 Error: too many recipients").await;
        }

        let (address, _) = path_and_parameters(rest);
        let scripted = self.scripted(Moment::Recipient(&address));
        let answer = scripted.unwrap_or_else(|| HostAnswer::reply("250 2.1.5 Ok"));
        if answer.starts_with(b'2') {
            self.transaction.recipients.push(address);
        }

        self.perform(answer).await
    }

    async fn take_data(&mut self) -> io::Result<()> {
        if self.transaction.recipients.is_empty() {
            return self.say("503 5.5.1 Error: need RCPT command").await;
        }

        let normally = || HostAnswer::reply("354 End data with <CR><LF>.<CR><LF>");
        let answer = self.scripted(Moment::Data).unwrap_or_else(normally);
        let is_expecting_data = answer.starts_with(b'3');
        self.perform(answer).await?;
        if !is_expecting_data {
            return Ok(());
        }

        let mut body = Vec::new();
        loop {
            let line = self.read_line().await?;
            if line == b".\r\n" {
                return self.finish_message(body, false).await;
            }

            body.extend_from_slice(line.strip_prefix(b".").unwrap_or(&line));
        }
    }

    async fn take_chunk(&mut self, rest: &str) -> io::Result<()> {
        let mut words = rest.split_ascii_whitespace();
        let size: usize = words.next().and_then(|size| size.parse().ok()).ok_or(io::ErrorKind::InvalidData)?;
        while self.unread.len() < size {
            self.read_more().await?;
        }

        self.transaction.chunks.extend(self.unread.drain(..size));
        if words.next().is_none() {
            return self.say("250 2.0.0 chunk received").await;
        }

        let body = std::mem::take(&mut self.transaction.chunks);
        self.finish_message(body, true).await
    }

    async fn finish_message(&mut self, body: Vec<u8>, is_chunked: bool) -> io::Result<()> {
        let is_too_large = self.behaviour().size_limit.is_some_and(|limit| body.len() > limit);
        let answer = if is_too_large {
            HostAnswer::reply("552 5.3.4 Message size exceeds fixed maximum message size")
        } else {
            let normally = || HostAnswer::reply("250 2.0.0 Ok: queued as 4F2E5C0A21");
            self.scripted(Moment::EndOfData).unwrap_or_else(normally)
        };
        let Transaction { sender, parameters, recipients, .. } = std::mem::take(&mut self.transaction);
        if answer.starts_with(b'2') || answer.keeps_message {
            self.accepted_messages += 1;
            self.shared.lock().messages.push(HostedMessage {
                sender: sender.unwrap_or_default(),
                recipients,
                parameters,
                body,
                is_encrypted: matches!(self.wire, Wire::Encrypted(_)),
                is_chunked,
            });
        }

        self.perform(answer).await
    }

    fn behaviour(&self) -> HostBehaviour {
        self.shared.lock().behaviour.clone()
    }

    fn scripted(&self, moment: Moment<'_>) -> Option<HostAnswer> {
        let script = self.shared.lock().script.clone();
        script.and_then(|script| script(moment))
    }

    fn record(&self, line: &str) {
        let conversation = &mut self.shared.lock().conversations[self.index];
        conversation.commands.push(line.to_owned());
        conversation.pipelined_commands += usize::from(!self.unread.is_empty());
    }

    async fn answer(&mut self, moment: Moment<'_>, otherwise: HostAnswer) -> io::Result<()> {
        let answer = self.scripted(moment).unwrap_or(otherwise);
        self.perform(answer).await
    }

    async fn say(&mut self, line: &str) -> io::Result<()> {
        self.perform(HostAnswer::reply(line)).await
    }

    async fn leave_with(&mut self, line: &str) -> io::Result<()> {
        self.perform(HostAnswer::reply(line).then(HostAnswer::close())).await
    }

    async fn perform(&mut self, answer: HostAnswer) -> io::Result<()> {
        for step in answer.steps {
            match step {
                Step::Say(text) => self.write(&text).await?,
                Step::Trickle(text) => {
                    for byte in text {
                        self.write(&[byte]).await?;
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                }
                Step::WaitFor(gate) => gate.pass().await,
                Step::StaySilent => future::pending().await,
                Step::Close => {
                    self.wire.stream()?.shutdown().await?;
                    let hang_up = async { while self.read_more().await.is_ok() {} };
                    let _ = tokio::time::timeout(TIME_TO_HANG_UP, hang_up).await;
                    return Err(io::ErrorKind::ConnectionAborted.into());
                }
                Step::Reset => {
                    self.wire.reset()?;
                    return Err(io::ErrorKind::ConnectionReset.into());
                }
            }
        }

        Ok(())
    }

    async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let stream = self.wire.stream()?;
        stream.write_all(bytes).await?;
        stream.flush().await
    }

    async fn read_line(&mut self) -> io::Result<Vec<u8>> {
        loop {
            if let Some(end) = self.unread.iter().position(|byte| *byte == b'\n') {
                return Ok(self.unread.drain(..=end).collect());
            }

            self.read_more().await?;
        }
    }

    async fn read_more(&mut self) -> io::Result<()> {
        match self.wire.stream()?.read_buf(&mut self.unread).await? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Ok(()),
        }
    }
}

fn path_and_parameters(rest: &str) -> (String, Vec<String>) {
    let (path, parameters) = rest.split_once('>').unwrap_or((rest, ""));
    let address = path.split_once('<').map_or(path, |(_, address)| address);
    (address.to_owned(), parameters.split_ascii_whitespace().map(str::to_owned).collect())
}
