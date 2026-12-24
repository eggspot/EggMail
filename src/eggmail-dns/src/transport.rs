use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use eggmail_core::BoxFuture;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time;

use crate::error::{DnsError, DnsFailure};
use crate::options::{DnsResolverOptions, InvalidDnsOptions};
use crate::records::ResponseCode;
use crate::resolver::DnsTransport;
use crate::wire::{FLAG_TRUNCATED, HEADER_LENGTH, Header, MAX_MESSAGE_LENGTH, is_response_to, question};

pub struct UdpTcpTransport {
    options: DnsResolverOptions,
    preferred_server: AtomicUsize,
}

enum ServerFailure {
    Unusable(DnsError),
    Retryable(DnsError),
}

impl UdpTcpTransport {
    pub fn new(options: DnsResolverOptions) -> Result<Self, InvalidDnsOptions> {
        options.validate()?;
        if options.servers.is_empty() {
            return Err(InvalidDnsOptions("at least one DNS server must be configured"));
        }

        Ok(Self { options, preferred_server: AtomicUsize::new(0) })
    }

    async fn ask_every_server(&self, query: &[u8]) -> Result<Vec<u8>, DnsError> {
        let length = u16::try_from(query.len()).ok();
        let is_single_question = Header::read(query).is_some_and(|header| header.question_count == 1);
        let (Some(length), true, Some(_)) = (length, is_single_question, question(query)) else {
            let message = "The query is not a well-formed single-question DNS message.";
            return Err(DnsError::new(DnsFailure::InvalidRequest, message));
        };

        let servers = &self.options.servers;
        let first = self.preferred_server.load(Ordering::Relaxed);
        let mut remaining: Vec<usize> = (0..servers.len()).map(|index| (first + index) % servers.len()).collect();
        let mut unhelpful_response = None;
        let mut last_error = None;
        let mut timeout = self.options.attempt_timeout;
        for _ in 0..self.options.attempts {
            let mut still_usable = Vec::with_capacity(remaining.len());
            for index in remaining {
                match self.ask(servers[index], query, length, timeout).await {
                    Ok(response) if is_unhelpful(&response) => unhelpful_response = Some(response),
                    Ok(response) => {
                        self.preferred_server.store(index, Ordering::Relaxed);
                        return Ok(response);
                    }
                    Err(ServerFailure::Unusable(error)) => last_error = Some(error),
                    Err(ServerFailure::Retryable(error)) => {
                        last_error = Some(error);
                        still_usable.push(index);
                    }
                }
            }

            remaining = still_usable;
            timeout = timeout.mul_f64(self.options.backoff_multiplier).min(self.options.max_attempt_timeout);
        }

        match (unhelpful_response, last_error) {
            (Some(response), _) => Ok(response),
            (None, Some(error)) => Err(error),
            (None, None) => Err(DnsError::new(DnsFailure::Timeout, "No DNS server answered.")),
        }
    }

    async fn ask(
        &self,
        server: SocketAddr,
        query: &[u8],
        length: u16,
        timeout: Duration,
    ) -> Result<Vec<u8>, ServerFailure> {
        let response = within(timeout, server, self.ask_over_udp(server, query)).await?;
        if !Header::read(&response).is_some_and(|header| header.has(FLAG_TRUNCATED)) {
            return Ok(response);
        }

        if !self.options.enable_tcp_fallback {
            return Err(ServerFailure::Retryable(DnsError::mismatch(format!(
                "DNS server {server} truncated the response and TCP fallback is disabled."
            ))));
        }

        within(timeout, server, self.ask_over_tcp(server, query, length)).await
    }

    async fn ask_over_udp(&self, server: SocketAddr, query: &[u8]) -> Result<Vec<u8>, ServerFailure> {
        let any_port: SocketAddr = match server {
            SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
            SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
        };
        let unreachable = |error| unreachable(server, &error);
        let socket = UdpSocket::bind(any_port).await.map_err(unreachable)?;
        socket.connect(server).await.map_err(unreachable)?;
        socket.send(query).await.map_err(unreachable)?;
        let mut buffer = vec![0; MAX_MESSAGE_LENGTH];
        loop {
            let received = socket.recv(&mut buffer).await.map_err(unreachable)?;
            if is_response_to(query, &buffer[..received], self.options.randomize_name_case) {
                return Ok(buffer[..received].to_vec());
            }
        }
    }

    async fn ask_over_tcp(&self, server: SocketAddr, query: &[u8], length: u16) -> Result<Vec<u8>, ServerFailure> {
        let unreachable = |error| unreachable(server, &error);
        let mut stream = TcpStream::connect(server).await.map_err(unreachable)?;
        stream.set_nodelay(true).map_err(unreachable)?;
        let framed = [&length.to_be_bytes()[..], query].concat();
        stream.write_all(&framed).await.map_err(unreachable)?;
        let length = usize::from(stream.read_u16().await.map_err(unreachable)?);
        if length < HEADER_LENGTH {
            let message = format!("DNS server {server} sent a TCP response of {length} bytes.");
            return Err(ServerFailure::Retryable(DnsError::new(DnsFailure::MalformedResponse, message)));
        }

        let mut response = vec![0; length];
        stream.read_exact(&mut response).await.map_err(unreachable)?;
        if !is_response_to(query, &response, self.options.randomize_name_case) {
            return Err(ServerFailure::Retryable(DnsError::mismatch(format!(
                "DNS server {server} sent a TCP response that does not match the query."
            ))));
        }

        Ok(response)
    }
}

impl DnsTransport for UdpTcpTransport {
    fn exchange<'a>(&'a self, query: &'a [u8]) -> BoxFuture<'a, Result<Vec<u8>, DnsError>> {
        Box::pin(self.ask_every_server(query))
    }
}

async fn within(
    timeout: Duration,
    server: SocketAddr,
    exchange: impl Future<Output = Result<Vec<u8>, ServerFailure>>,
) -> Result<Vec<u8>, ServerFailure> {
    time::timeout(timeout, exchange).await.unwrap_or_else(|_| {
        let message = format!("DNS server {server} did not answer within {} ms.", timeout.as_millis());
        Err(ServerFailure::Retryable(DnsError::new(DnsFailure::Timeout, message)))
    })
}

fn unreachable(server: SocketAddr, error: &io::Error) -> ServerFailure {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        let message = format!("DNS server {server} closed the TCP connection before sending a full response.");
        return ServerFailure::Retryable(DnsError::new(DnsFailure::Network, message));
    }

    let message = format!("DNS server {server} is unreachable: {error}.");
    ServerFailure::Unusable(DnsError::new(DnsFailure::Network, message))
}

fn is_unhelpful(response: &[u8]) -> bool {
    let code = Header::read(response).map_or(ResponseCode::SERVER_FAILURE, |header| header.code());
    matches!(
        code,
        ResponseCode::SERVER_FAILURE
            | ResponseCode::REFUSED
            | ResponseCode::NOT_IMPLEMENTED
            | ResponseCode::FORMAT_ERROR
    )
}
