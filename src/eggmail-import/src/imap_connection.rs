use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::{Buf, Bytes, BytesMut};
use eggmail_tls::Transport;
use rustls::ClientConfig;
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::imap_response::{Response, literal_in};
use crate::imap_source::ImapError;

const READ_SIZE: usize = 64 * 1024;
const MAX_LINE: usize = 16 * 1024 * 1024;
const MAX_SKIPPED_LITERAL: u64 = 1024 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) struct Connection {
    transport: Transport,
    unread: BytesMut,
    max_literal: u64,
    time_limit: Duration,
}

impl Connection {
    pub(crate) async fn open(
        addresses: &[SocketAddr],
        max_literal: u64,
        time_limit: Duration,
    ) -> Result<Self, ImapError> {
        let mut last_error = io::ErrorKind::AddrNotAvailable.into();
        for address in addresses {
            match timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
                Ok(Ok(stream)) => {
                    let transport = Transport::Plain(stream);
                    return Ok(Self { transport, unread: BytesMut::new(), max_literal, time_limit });
                }
                Ok(Err(error)) => last_error = error,
                Err(_) => last_error = io::ErrorKind::TimedOut.into(),
            }
        }

        Err(ImapError::Unreachable(last_error))
    }

    pub(crate) async fn start_tls(&mut self, config: Arc<ClientConfig>, server_name: &str) -> Result<(), ImapError> {
        if !self.unread.is_empty() {
            return Err(ImapError::Unexpected("text sent ahead of the encryption"));
        }

        match timeout(CONNECT_TIMEOUT, self.transport.start_tls(config, server_name)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) if error.kind() == io::ErrorKind::InvalidData => Err(ImapError::NotSecure(error)),
            Ok(Err(error)) => Err(ImapError::Disconnected(error)),
            Err(_) => Err(ImapError::TimedOut),
        }
    }

    pub(crate) async fn send(&mut self, line: &str) -> Result<(), ImapError> {
        let line = format!("{line}\r\n");
        match timeout(self.time_limit, self.transport.write(line.as_bytes())).await {
            Ok(outcome) => outcome.map_err(ImapError::Disconnected),
            Err(_) => Err(ImapError::TimedOut),
        }
    }

    pub(crate) async fn response(&mut self) -> Result<Response, ImapError> {
        let mut response = BytesMut::new();
        loop {
            let line = self.line().await?;
            let Some((size_at, size)) = literal_in(&line) else {
                response.extend_from_slice(&line);
                break;
            };
            if size <= self.max_literal {
                response.extend_from_slice(&line);
                response.extend_from_slice(b"\r\n");
                self.read_literal(size, &mut response).await?;
            } else {
                response.extend_from_slice(&line[..size_at]);
                response.extend_from_slice(b"NIL");
                self.skip_literal(size).await?;
            }
        }

        Response::parse(&response.freeze()).ok_or(ImapError::Unexpected("a response that is not IMAP"))
    }

    async fn line(&mut self) -> Result<Bytes, ImapError> {
        let mut searched = 0;
        loop {
            if let Some(found) = memchr::memchr(b'\n', &self.unread[searched..]) {
                let mut line = self.unread.split_to(searched + found + 1);
                line.truncate(line.len() - if line.ends_with(b"\r\n") { 2 } else { 1 });
                return Ok(line.freeze());
            }

            searched = self.unread.len();
            if searched > MAX_LINE {
                return Err(ImapError::Unexpected("a line that never ends"));
            }

            self.read_more().await?;
        }
    }

    async fn read_literal(&mut self, size: u64, response: &mut BytesMut) -> Result<(), ImapError> {
        let mut missing = usize::try_from(size).map_err(|_| ImapError::Unexpected("a literal without end"))?;
        while missing > 0 {
            if self.unread.is_empty() {
                self.read_more().await?;
            }

            let length = missing.min(self.unread.len());
            response.extend_from_slice(&self.unread[..length]);
            self.unread.advance(length);
            missing -= length;
        }

        Ok(())
    }

    async fn skip_literal(&mut self, size: u64) -> Result<(), ImapError> {
        if size > MAX_SKIPPED_LITERAL {
            return Err(ImapError::Unexpected("a literal without end"));
        }

        let mut missing = size;
        while missing > 0 {
            if self.unread.is_empty() {
                self.read_more().await?;
            }

            let length = usize::try_from(missing).unwrap_or(usize::MAX).min(self.unread.len());
            self.unread.advance(length);
            missing -= length as u64;
        }

        Ok(())
    }

    async fn read_more(&mut self) -> Result<(), ImapError> {
        self.unread.reserve(READ_SIZE);
        match timeout(self.time_limit, self.transport.read(&mut self.unread)).await {
            Ok(Ok(0)) => Err(ImapError::Disconnected(io::ErrorKind::UnexpectedEof.into())),
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => Err(ImapError::Disconnected(error)),
            Err(_) => Err(ImapError::TimedOut),
        }
    }
}
