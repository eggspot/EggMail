use std::future::Future;
use std::time::Duration;

use bytes::{Buf, Bytes, BytesMut};
use eggmail_core::{MemoryReservation, MemoryShare, ServerPhase as Phase};
use eggmail_tls::Transport;
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

use crate::command_scanner::{CommandScanner, Scanned, appends_message, tag_of};
use crate::response::{Outcome, append_line};

const READ_SIZE: usize = 16 * 1024;
const WRITE_SIZE: usize = 256 * 1024;
const FLUSH_ABOVE: usize = 64 * 1024;
const MAX_DISCARDED: u64 = 1024 * 1024 * 1024;
const CLOSING_TIME: Duration = Duration::from_secs(2);
const SHUTTING_DOWN: &str = "The server is shutting down";
const TOO_LONG: &str = "The command is too long";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum End {
    Disconnected,
    Saying(&'static str),
}

pub(crate) async fn unless_stopping<T>(
    phase: &mut watch::Receiver<Phase>,
    work: impl Future<Output = T>,
) -> Result<T, End> {
    tokio::select! {
        biased;
        value = work => Ok(value),
        () = Phase::Stopping.reached(phase) => Err(End::Saying(SHUTTING_DOWN)),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ReadLimits {
    pub(crate) max_command: usize,
    pub(crate) max_literal: u64,
    pub(crate) max_message: Option<u64>,
}

pub(crate) enum Received {
    Command { line: Bytes, memory: Option<MemoryReservation> },
    Refused { tag: String, outcome: Outcome },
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

    pub(crate) async fn start_tls(&mut self, acceptor: &TlsAcceptor, time_limit: Duration) -> bool {
        let handshake = timeout(time_limit, self.transport.accept_tls(acceptor));
        matches!(unless_stopping(&mut self.phase, handshake).await, Ok(Ok(Ok(_))))
    }

    pub(crate) fn output(&mut self) -> &mut Vec<u8> {
        &mut self.unsent
    }

    pub(crate) fn say(&mut self, line: &str) {
        append_line(&mut self.unsent, line);
    }

    pub(crate) fn answer(&mut self, tag: &str, outcome: &Outcome) {
        outcome.append_to(&mut self.unsent, tag);
    }

    pub(crate) fn has_unread_input(&self) -> bool {
        !self.unread.is_empty()
    }

    pub(crate) async fn flush(&mut self) -> Result<(), End> {
        let unsent = std::mem::take(&mut self.unsent);
        self.write(&unsent).await?;
        if unsent.capacity() <= FLUSH_ABOVE * 2 {
            self.unsent = unsent;
            self.unsent.clear();
        }

        Ok(())
    }

    pub(crate) async fn flush_when_large(&mut self) -> Result<(), End> {
        if self.unsent.len() > FLUSH_ABOVE { self.flush().await } else { Ok(()) }
    }

    pub(crate) async fn send(&mut self, content: &[u8]) -> Result<(), End> {
        if content.len() <= FLUSH_ABOVE {
            self.unsent.extend_from_slice(content);
            return self.flush_when_large().await;
        }

        self.flush().await?;
        self.write(content).await
    }

    async fn write(&mut self, content: &[u8]) -> Result<(), End> {
        for part in content.chunks(WRITE_SIZE) {
            match timeout(self.write_timeout, self.transport.write(part)).await {
                Ok(Ok(())) => {}
                _ => return Err(End::Disconnected),
            }
        }

        Ok(())
    }

    async fn read_more(&mut self, time_limit: Duration) -> Result<(), End> {
        self.flush().await?;
        let last_phase = if self.unread.is_empty() { Phase::Closing } else { Phase::Stopping };
        self.unread.reserve(READ_SIZE);
        tokio::select! {
            biased;
            () = last_phase.reached(&mut self.phase) => Err(End::Saying(SHUTTING_DOWN)),
            outcome = timeout(time_limit, self.transport.read(&mut self.unread)) => match outcome {
                Err(_) => Err(End::Saying("The connection was idle for too long")),
                Ok(Ok(length)) if length > 0 => Ok(()),
                Ok(_) => Err(End::Disconnected),
            },
        }
    }

    pub(crate) async fn hears_within(&mut self, time_limit: Duration) -> Result<bool, End> {
        if self.has_unread_input() {
            return Ok(true);
        }

        match timeout(time_limit, self.read_more(Duration::MAX)).await {
            Ok(outcome) => outcome.map(|()| true),
            Err(_) => Ok(false),
        }
    }

    pub(crate) async fn read_line(&mut self, max_length: usize, time_limit: Duration) -> Result<Bytes, End> {
        loop {
            if let Some(end) = memchr::memchr(b'\n', &self.unread) {
                let line = self.unread.split_to(end + 1);
                return Ok(line.freeze());
            }

            if self.unread.len() > max_length {
                return Err(End::Saying(TOO_LONG));
            }

            self.read_more(time_limit).await?;
        }
    }

    pub(crate) async fn read_command(
        &mut self,
        limits: &ReadLimits,
        memory: &MemoryShare,
        time_limit: Duration,
    ) -> Result<Received, End> {
        let mut scanner = CommandScanner::default();
        let mut allowance = limits.max_command as u64;
        let mut reservation: Option<MemoryReservation> = None;
        loop {
            match scanner.scan(&self.unread) {
                Scanned::Complete { length } => {
                    let line = self.unread.split_to(length).freeze();
                    if !line.trim_ascii().is_empty() {
                        return Ok(Received::Command { line, memory: reservation });
                    }

                    scanner = CommandScanner::default();
                }
                Scanned::Unfinished if self.unread.len() as u64 > allowance => {
                    return Err(End::Saying(TOO_LONG));
                }
                Scanned::Unfinished => self.read_more(time_limit).await?,
                Scanned::Literal { size, is_synchronizing } => {
                    let max_message = limits.max_message.filter(|_| appends_message(&self.unread));
                    let end = scanner.line_start() as u64 + size.min(MAX_DISCARDED + 1);
                    let refusal = if max_message.map_or(size > limits.max_literal || end > allowance, |max| size > max)
                    {
                        Some(Outcome::no("This is larger than the server accepts").with_code("TOOBIG"))
                    } else if max_message.is_some() && !reserve(&mut reservation, memory, size) {
                        Some(Outcome::no("The server is busy, try again later").with_code("UNAVAILABLE"))
                    } else {
                        None
                    };
                    if let Some(outcome) = refusal {
                        let tag = tag_of(&self.unread);
                        let command_end = scanner.line_start();
                        drop(reservation);
                        self.discard_command(command_end, size, is_synchronizing, time_limit).await?;
                        return Ok(Received::Refused { tag, outcome });
                    }

                    let size = usize::try_from(size).map_err(|_| End::Saying(TOO_LONG))?;
                    if max_message.is_some() {
                        allowance += size as u64;
                        self.unread.reserve(size);
                    }

                    scanner.accept_literal(size);
                    if is_synchronizing {
                        self.say("+ Ready");
                    }
                }
            }
        }
    }

    async fn discard_command(
        &mut self,
        announced_at: usize,
        mut literal_size: u64,
        mut is_synchronizing: bool,
        time_limit: Duration,
    ) -> Result<(), End> {
        self.unread.advance(announced_at);
        while !is_synchronizing {
            self.discard(literal_size, time_limit).await?;
            let rest = self.read_line(READ_SIZE, time_limit).await?;
            match CommandScanner::default().scan(&rest) {
                Scanned::Literal { size, is_synchronizing: waits } => {
                    literal_size = size;
                    is_synchronizing = waits;
                }
                _ => return Ok(()),
            }
        }

        Ok(())
    }

    async fn discard(&mut self, size: u64, time_limit: Duration) -> Result<(), End> {
        if size > MAX_DISCARDED {
            return Err(End::Saying(TOO_LONG));
        }

        let mut left = size;
        loop {
            let length = usize::try_from(left).unwrap_or(usize::MAX).min(self.unread.len());
            self.unread.advance(length);
            left -= length as u64;
            if left == 0 {
                return Ok(());
            }

            self.read_more(time_limit).await?;
        }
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

fn reserve(reservation: &mut Option<MemoryReservation>, memory: &MemoryShare, size: u64) -> bool {
    let reservation = reservation.get_or_insert_with(|| memory.nothing_reserved());
    reservation.grow_to(reservation.bytes().saturating_add(size))
}
