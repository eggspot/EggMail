use std::future::Future;
use std::time::Duration;

use bytes::{Buf, BytesMut};
use eggmail_smtp_protocol::line_scanner::LINE_ENDING_LENGTH;
use eggmail_smtp_protocol::{LineEndingViolation, LineError, Reply, next_line, replies};
use eggmail_tls::{NegotiatedTls, Transport};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

const READ_SIZE: usize = 16 * 1024;
const CLOSING_TIME: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Phase {
    Running,
    Closing,
    Stopping,
}

pub(crate) async fn reached(phase: &mut watch::Receiver<Phase>, awaited: Phase) {
    let _ = phase.wait_for(|phase| *phase >= awaited).await;
}

pub(crate) async fn unless_stopping<T>(
    phase: &mut watch::Receiver<Phase>,
    work: impl Future<Output = T>,
) -> Result<T, End> {
    tokio::select! {
        biased;
        value = work => Ok(value),
        () = reached(phase, Phase::Stopping) => Err(End::Saying(replies::SHUTTING_DOWN)),
    }
}

#[derive(Debug)]
pub(crate) enum End {
    Disconnected,
    Saying(Reply),
    BrokenLine(LineError),
    BrokenContent(LineEndingViolation),
}

impl End {
    pub(crate) fn reply(&self) -> Option<Reply> {
        match self {
            Self::Disconnected => None,
            Self::Saying(reply) => Some(reply.clone()),
            Self::BrokenLine(LineError::TooLong) => Some(replies::LINE_TOO_LONG),
            Self::BrokenLine(LineError::BareLf | LineError::BareCr) | Self::BrokenContent(_) => {
                Some(replies::BARE_LINE_ENDING)
            }
        }
    }
}

pub(crate) struct Connection {
    transport: Transport,
    unread: BytesMut,
    unsent: Vec<u8>,
    write_timeout: Duration,
    phase: watch::Receiver<Phase>,
}

impl Connection {
    pub(crate) fn new(stream: TcpStream, write_timeout: Duration, phase: watch::Receiver<Phase>) -> Self {
        Self {
            transport: Transport::Plain(stream),
            unread: BytesMut::new(),
            unsent: Vec::new(),
            write_timeout,
            phase,
        }
    }

    pub(crate) fn unread(&self) -> &[u8] {
        &self.unread
    }

    pub(crate) fn consume(&mut self, length: usize) {
        self.unread.advance(length);
    }

    pub(crate) fn say(&mut self, reply: &Reply, includes_enhanced_code: bool) {
        reply.append_to(&mut self.unsent, includes_enhanced_code);
    }

    pub(crate) async fn flush(&mut self) -> Result<(), End> {
        if self.unsent.is_empty() {
            return Ok(());
        }

        let outcome = timeout(self.write_timeout, self.transport.write(&self.unsent)).await;
        self.unsent.clear();
        match outcome {
            Ok(Ok(())) => Ok(()),
            _ => Err(End::Disconnected),
        }
    }

    pub(crate) async fn read_more(&mut self, time_limit: Duration) -> Result<(), End> {
        self.flush().await?;
        self.unread.reserve(READ_SIZE);
        tokio::select! {
            biased;
            () = reached(&mut self.phase, Phase::Stopping) => Err(End::Saying(replies::SHUTTING_DOWN)),
            outcome = timeout(time_limit, self.transport.read(&mut self.unread)) => match outcome {
                Err(_) => Err(End::Saying(replies::TIMEOUT)),
                Ok(Ok(length)) if length > 0 => Ok(()),
                Ok(_) => Err(End::Disconnected),
            },
        }
    }

    pub(crate) async fn read_line(&mut self, max_length: usize, time_limit: Duration) -> Result<BytesMut, End> {
        loop {
            let length = next_line(&self.unread, max_length).map_err(End::BrokenLine)?.map(<[u8]>::len);
            if let Some(length) = length {
                let line = self.unread.split_to(length);
                self.unread.advance(LINE_ENDING_LENGTH);
                return Ok(line);
            }

            self.read_more(time_limit).await?;
        }
    }

    pub(crate) async fn start_tls(&mut self, acceptor: &TlsAcceptor, time_limit: Duration) -> Option<NegotiatedTls> {
        let handshake = timeout(time_limit, self.transport.accept_tls(acceptor));
        unless_stopping(&mut self.phase, handshake).await.ok()?.ok()?.ok()
    }

    pub(crate) async fn close(mut self) {
        let _ = timeout(CLOSING_TIME, async {
            if self.flush().await.is_ok() && self.transport.shut_down().await.is_ok() {
                self.wait_for_the_client_to_close().await;
            }
        })
        .await;
    }

    async fn wait_for_the_client_to_close(&mut self) {
        loop {
            self.unread.clear();
            self.unread.reserve(READ_SIZE);
            if !matches!(self.transport.read(&mut self.unread).await, Ok(length) if length > 0) {
                return;
            }
        }
    }
}
