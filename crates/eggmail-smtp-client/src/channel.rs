use std::io;
use std::sync::Arc;
use std::time::Duration;

use bytes::{Buf, BytesMut};
use eggmail_smtp_protocol::{ParsedReply, Reply, parse_reply};
use eggmail_tls::{NegotiatedTls, PeerVerifier, Transport};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::error::{ClientError, ClientErrorKind, Stage};

const READ_SIZE: usize = 4 * 1024;

pub(crate) struct Channel {
    transport: Transport,
    unread: BytesMut,
    pub(crate) unsent: Vec<u8>,
}

impl Channel {
    pub(crate) fn new(stream: TcpStream) -> Self {
        Self { transport: Transport::Plain(stream), unread: BytesMut::new(), unsent: Vec::new() }
    }

    pub(crate) fn has_unread(&self) -> bool {
        !self.unread.is_empty()
    }

    pub(crate) fn write_line(&mut self, line: &str) {
        self.unsent.extend_from_slice(line.as_bytes());
        self.unsent.extend_from_slice(b"\r\n");
    }

    pub(crate) async fn flush(&mut self, stage: Stage, time_limit: Duration) -> Result<(), ClientError> {
        if self.unsent.is_empty() {
            return Ok(());
        }

        let outcome = timeout(time_limit, self.transport.write(&self.unsent)).await;
        self.unsent.clear();
        match outcome {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(ClientError::new(stage, ClientErrorKind::Broken(error))),
            Err(_) => Err(ClientError::new(stage, ClientErrorKind::TimedOut)),
        }
    }

    pub(crate) async fn next_reply(&mut self, stage: Stage, time_limit: Duration) -> Result<Reply, ClientError> {
        self.flush(stage, time_limit).await?;
        timeout(time_limit, self.read_reply())
            .await
            .unwrap_or(Err(ClientErrorKind::TimedOut))
            .map_err(|kind| ClientError::new(stage, kind))
    }

    async fn read_reply(&mut self) -> Result<Reply, ClientErrorKind> {
        loop {
            match parse_reply(&self.unread) {
                ParsedReply::Complete { reply, consumed } => {
                    self.unread.advance(consumed);
                    return Ok(reply);
                }
                ParsedReply::Invalid => return Err(ClientErrorKind::InvalidReply),
                ParsedReply::NeedsMore => {}
            }

            self.unread.reserve(READ_SIZE);
            match self.transport.read(&mut self.unread).await {
                Ok(0) => return Err(ClientErrorKind::ClosedByServer),
                Ok(_) => {}
                Err(error) => return Err(ClientErrorKind::Broken(error)),
            }
        }
    }

    pub(crate) async fn start_tls(
        &mut self,
        verifier: &Arc<PeerVerifier>,
        server_name: &str,
        time_limit: Duration,
    ) -> io::Result<NegotiatedTls> {
        let config = verifier.client_config().map_err(io::Error::other)?;
        timeout(time_limit, self.transport.start_tls(Arc::new(config), server_name)).await?
    }

    pub(crate) async fn shut_down(&mut self) {
        let _ = self.transport.shut_down().await;
    }
}
