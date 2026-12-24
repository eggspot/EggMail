use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eggmail_core::BoxFuture;
use eggmail_dns::{DnsError, DnsMessage, DnsTransport, RecordType};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::JoinSet;

use crate::packets::Packet;

#[derive(Clone)]
pub(crate) struct AskedQuery {
    pub bytes: Vec<u8>,
    pub name: String,
    pub record_type: RecordType,
}

impl AskedQuery {
    fn read(bytes: &[u8]) -> Self {
        let question = DnsMessage::parse(bytes).expect("a query").question.expect("a question");
        Self { bytes: bytes.to_vec(), name: question.name, record_type: question.record_type }
    }

    pub(crate) fn reply(&self) -> Packet {
        Packet::reply_to(&self.bytes)
    }

    pub(crate) fn echo(&self) -> Vec<u8> {
        self.reply().address(&self.name, "192.0.2.1").build()
    }

    pub(crate) fn id(&self) -> u16 {
        u16::from_be_bytes([self.bytes[0], self.bytes[1]])
    }

    pub(crate) fn has_edns(&self) -> bool {
        DnsMessage::parse(&self.bytes).expect("a query").header.additional_count > 0
    }
}

type Answer = Result<Vec<u8>, DnsError>;
type Handler = Box<dyn Fn(AskedQuery) -> BoxFuture<'static, Answer> + Send + Sync>;

pub(crate) struct FakeTransport {
    handler: Handler,
    queries: Mutex<Vec<AskedQuery>>,
}

impl FakeTransport {
    pub(crate) fn answering(answer: impl Fn(&AskedQuery) -> Vec<u8> + Send + Sync + 'static) -> Arc<Self> {
        Self::with(move |query| Ok(answer(query)))
    }

    pub(crate) fn with(answer: impl Fn(&AskedQuery) -> Answer + Send + Sync + 'static) -> Arc<Self> {
        Self::waiting(move |query| Box::pin(std::future::ready(answer(&query))))
    }

    pub(crate) fn waiting(
        handler: impl Fn(AskedQuery) -> BoxFuture<'static, Answer> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self { handler: Box::new(handler), queries: Mutex::default() })
    }

    pub(crate) fn calls(&self) -> usize {
        self.queries.lock().expect("an unpoisoned lock").len()
    }

    pub(crate) fn queries(&self) -> Vec<AskedQuery> {
        self.queries.lock().expect("an unpoisoned lock").clone()
    }
}

impl DnsTransport for FakeTransport {
    fn exchange<'a>(&'a self, query: &'a [u8]) -> BoxFuture<'a, Answer> {
        let query = AskedQuery::read(query);
        self.queries.lock().expect("an unpoisoned lock").push(query.clone());
        (self.handler)(query)
    }
}

pub(crate) struct Received {
    pub query: AskedQuery,
    pub is_tcp: bool,
    pub sequence: usize,
    pub from: SocketAddr,
}

type Responder = dyn Fn(&Received) -> Vec<Vec<u8>> + Send + Sync;

pub(crate) struct LoopbackServer {
    pub address: SocketAddr,
    counts: Arc<Counts>,
    _tasks: JoinSet<()>,
}

const PORTS_TRIED: usize = 200;

#[derive(Default)]
struct Counts {
    udp: AtomicUsize,
    tcp: AtomicUsize,
}

impl LoopbackServer {
    pub(crate) async fn start(respond: impl Fn(&Received) -> Vec<Vec<u8>> + Send + Sync + 'static) -> Self {
        Self::start_on("127.0.0.1", respond).await.expect("a loopback server")
    }

    pub(crate) async fn start_on(
        host: &str,
        respond: impl Fn(&Received) -> Vec<Vec<u8>> + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let (udp, tcp) = bind_same_port(host).await?;
        let address = udp.local_addr()?;
        let counts = Arc::new(Counts::default());
        let respond: Arc<Responder> = Arc::new(respond);
        let mut tasks = JoinSet::new();
        tasks.spawn(serve_udp(udp, Arc::clone(&respond), Arc::clone(&counts)));
        tasks.spawn(serve_tcp(tcp, respond, Arc::clone(&counts)));
        Ok(Self { address, counts, _tasks: tasks })
    }

    pub(crate) async fn silent() -> Self {
        Self::start(|_| Vec::new()).await
    }

    pub(crate) fn udp_queries(&self) -> usize {
        self.counts.udp.load(Ordering::SeqCst)
    }

    pub(crate) fn tcp_queries(&self) -> usize {
        self.counts.tcp.load(Ordering::SeqCst)
    }
}

async fn bind_same_port(host: &str) -> io::Result<(UdpSocket, TcpListener)> {
    for _ in 0..PORTS_TRIED {
        let tcp = TcpListener::bind((host, 0)).await?;
        if let Ok(udp) = UdpSocket::bind(tcp.local_addr()?).await {
            return Ok((udp, tcp));
        }

        let udp = UdpSocket::bind((host, 0)).await?;
        if let Ok(tcp) = TcpListener::bind(udp.local_addr()?).await {
            return Ok((udp, tcp));
        }
    }

    Err(io::Error::other("no port is free for both UDP and TCP"))
}

impl Counts {
    fn received(&self, bytes: &[u8], is_tcp: bool, from: SocketAddr) -> Received {
        let counter = if is_tcp { &self.tcp } else { &self.udp };
        counter.fetch_add(1, Ordering::SeqCst);
        let sequence = self.udp.load(Ordering::SeqCst) + self.tcp.load(Ordering::SeqCst);
        Received { query: AskedQuery::read(bytes), is_tcp, sequence, from }
    }
}

async fn serve_udp(socket: UdpSocket, respond: Arc<Responder>, counts: Arc<Counts>) {
    let mut buffer = vec![0; 65_535];
    loop {
        if let Ok((length, from)) = socket.recv_from(&mut buffer).await {
            for datagram in respond(&counts.received(&buffer[..length], false, from)) {
                let _ = socket.send_to(&datagram, from).await;
            }
        }
    }
}

async fn serve_tcp(listener: TcpListener, respond: Arc<Responder>, counts: Arc<Counts>) {
    while let Ok((stream, from)) = listener.accept().await {
        let _ = answer_once(stream, from, &*respond, &counts).await;
    }
}

async fn answer_once(mut stream: TcpStream, from: SocketAddr, respond: &Responder, counts: &Counts) -> io::Result<()> {
    let mut query = vec![0; usize::from(stream.read_u16().await?)];
    stream.read_exact(&mut query).await?;
    for message in respond(&counts.received(&query, true, from)) {
        stream.write_u16(u16::try_from(message.len()).expect("a message of at most 64 KiB")).await?;
        stream.write_all(&message).await?;
    }

    stream.shutdown().await
}
