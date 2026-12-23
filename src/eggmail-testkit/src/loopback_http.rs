use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eggmail_core::BoxFuture;
use rustls::ServerConfig;
use rustls::crypto::aws_lc_rs::default_provider;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;

use crate::localhost_tls::LocalhostTls;

const HEAD_END: &[u8] = b"\r\n\r\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedCall {
    pub request_line: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl ReceivedCall {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

type Answer = dyn Fn(&ReceivedCall) -> BoxFuture<'static, Option<Vec<u8>>> + Send + Sync;

struct Seen {
    answer: Box<Answer>,
    connections: AtomicUsize,
    calls: Mutex<Vec<ReceivedCall>>,
}

impl Seen {
    fn calls(&self) -> MutexGuard<'_, Vec<ReceivedCall>> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct LoopbackHttp {
    pub address: SocketAddr,
    seen: Arc<Seen>,
    accept_loop: JoinHandle<()>,
}

impl LoopbackHttp {
    pub async fn answering(response: impl Into<String>) -> Self {
        let response = response.into();
        Self::start(None, at_once(move |_| Some(response.clone()))).await
    }

    pub async fn answering_with(answer: impl Fn(&ReceivedCall) -> Option<String> + Send + Sync + 'static) -> Self {
        Self::start(None, at_once(answer)).await
    }

    pub async fn answering_with_bytes(answer: impl Fn(&ReceivedCall) -> Vec<u8> + Send + Sync + 'static) -> Self {
        Self::start(None, Box::new(move |call| Box::pin(std::future::ready(Some(answer(call)))))).await
    }

    pub async fn answering_later<F>(answer: impl Fn(&ReceivedCall) -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = String> + Send + 'static,
    {
        let later = move |call: &ReceivedCall| -> BoxFuture<'static, Option<Vec<u8>>> {
            let answer = answer(call);
            Box::pin(async move { Some(answer.await.into_bytes()) })
        };
        Self::start(None, Box::new(later)).await
    }

    pub async fn encrypted(tls: &LocalhostTls, response: impl Into<String>) -> Self {
        let response = response.into();
        Self::encrypted_with(tls, move |_| Some(response.clone())).await
    }

    pub async fn encrypted_with(
        tls: &LocalhostTls,
        answer: impl Fn(&ReceivedCall) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .expect("supported protocol versions")
            .with_no_client_auth()
            .with_cert_resolver(tls.server_certificates());
        let tls = TlsAcceptor::from(Arc::new(config));
        Self::start(Some(tls), at_once(answer)).await
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn connections(&self) -> usize {
        self.seen.connections.load(Ordering::SeqCst)
    }

    pub fn calls(&self) -> Vec<ReceivedCall> {
        self.seen.calls().clone()
    }

    pub fn call_count(&self) -> usize {
        self.seen.calls().len()
    }

    async fn start(tls: Option<TlsAcceptor>, answer: Box<Answer>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        let seen = Arc::new(Seen { answer, connections: AtomicUsize::new(0), calls: Mutex::default() });
        let accept_loop = tokio::spawn(accept(listener, tls, Arc::clone(&seen)));
        Self { address, seen, accept_loop }
    }
}

fn at_once(answer: impl Fn(&ReceivedCall) -> Option<String> + Send + Sync + 'static) -> Box<Answer> {
    Box::new(move |call| Box::pin(std::future::ready(answer(call).map(String::into_bytes))))
}

impl Drop for LoopbackHttp {
    fn drop(&mut self) {
        self.accept_loop.abort();
    }
}

async fn accept(listener: TcpListener, tls: Option<TlsAcceptor>, seen: Arc<Seen>) {
    let mut conversations = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        seen.connections.fetch_add(1, Ordering::SeqCst);
        conversations.spawn(talk(stream, tls.clone(), Arc::clone(&seen)));
    }
}

async fn talk(stream: TcpStream, tls: Option<TlsAcceptor>, seen: Arc<Seen>) -> io::Result<()> {
    match tls {
        Some(tls) => serve(tls.accept(stream).await?, &seen).await,
        None => serve(stream, &seen).await,
    }
}

async fn serve(mut stream: impl AsyncRead + AsyncWrite + Unpin, seen: &Seen) -> io::Result<()> {
    let mut unread = Vec::new();
    loop {
        let call = read_call(&mut stream, &mut unread).await?;
        seen.calls().push(call.clone());
        let Some(response) = (seen.answer)(&call).await else {
            return std::future::pending().await;
        };
        stream.write_all(&response).await?;
        stream.flush().await?;
        let head = response.windows(HEAD_END.len()).position(|window| window == HEAD_END).unwrap_or(response.len());
        if String::from_utf8_lossy(&response[..head]).to_ascii_lowercase().contains("connection: close") {
            return stream.shutdown().await;
        }
    }
}

async fn read_call(stream: &mut (impl AsyncRead + Unpin), unread: &mut Vec<u8>) -> io::Result<ReceivedCall> {
    let head_length = loop {
        if let Some(end) = unread.windows(HEAD_END.len()).position(|window| window == HEAD_END) {
            break end;
        }

        read_more(stream, unread).await?;
    };
    let head: Vec<u8> = unread.drain(..head_length + HEAD_END.len()).collect();
    let head = String::from_utf8_lossy(&head[..head_length]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_owned();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_owned(), value.trim().to_owned()))
        .collect();
    let mut call = ReceivedCall { request_line, headers, body: Vec::new() };
    let body_length = call.header("content-length").and_then(|length| length.parse().ok()).unwrap_or(0);
    while unread.len() < body_length {
        read_more(stream, unread).await?;
    }

    call.body = unread.drain(..body_length).collect();
    Ok(call)
}

async fn read_more(stream: &mut (impl AsyncRead + Unpin), unread: &mut Vec<u8>) -> io::Result<()> {
    match stream.read_buf(unread).await? {
        0 => Err(io::ErrorKind::UnexpectedEof.into()),
        _ => Ok(()),
    }
}

pub fn http_response(status: u16, body: &str) -> String {
    format!("HTTP/1.1 {status} Answer\r\nContent-Length: {}\r\n\r\n{body}", body.len())
}
