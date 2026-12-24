use std::time::Duration;

use bytes::Bytes;
use eggmail_smtp_protocol::{Chunk, Command, CommandError, DataProgress, DataScanner, LineEndingCheck, Reply, replies};

use super::body::Body;
use super::{Conversation, Halt};
use crate::connection::{End, unless_stopping};
use crate::metrics;
use crate::received_header;
use crate::service::{Message, SessionHandler, SmtpService};

impl<S: SmtpService> Conversation<'_, S> {
    pub(super) async fn receive_data(&mut self) -> Result<(), End> {
        let mut body = self.start_message().await?;
        if let Some(refusal) = body.refusal() {
            let reply = refusal.reply.clone();
            metrics::REJECTED_MESSAGES.add(1);
            self.end_transaction();
            self.say(&reply);
            return Ok(());
        }

        self.say(&replies::START_DATA);
        match self.read_data(&mut body).await {
            Ok(()) => self.finish_message(body).await,
            Err(end) => Err(self.abandoned(&body, end)),
        }
    }

    pub(super) async fn receive_chunks(&mut self, first: Chunk) -> Result<(), End> {
        self.state.begin_chunking();
        let mut body = self.start_message().await?;
        match self.read_chunks(first, &mut body).await {
            Ok(()) => self.finish_message(body).await,
            Err(Halt::End(end)) => Err(self.abandoned(&body, end)),
            Err(Halt::Refused(reply)) => {
                self.report_refusal(&body, &reply);
                self.end_transaction();
                if reply.is_positive_completion() {
                    self.say(&reply);
                    return Ok(());
                }

                self.refuse(&reply)
            }
        }
    }

    pub(super) async fn discard(&mut self, chunk: Chunk) -> Result<(), End> {
        let started_at = self.shared.clock.monotonic();
        let mut remaining = chunk.size;
        while remaining > 0 {
            self.await_content(started_at).await?;
            let unread = self.connection.unread().len();
            let length = usize::try_from(remaining).map_or(unread, |remaining| remaining.min(unread));
            self.connection.consume(length);
            remaining -= length as u64;
        }

        Ok(())
    }

    async fn start_message(&mut self) -> Result<Body, End> {
        let start = self.handler.start_message(&self.session, &self.envelope);
        Ok(match unless_stopping(&mut self.phase, start).await? {
            Ok(limit) => {
                let max_size = self.max_message_size();
                Body::new(limit.map_or(max_size, |limit| limit.min(max_size)), &self.session.memory)
            }
            Err(refusal) => Body::refused_by_handler(refusal, &self.session.memory),
        })
    }

    async fn read_data(&mut self, body: &mut Body) -> Result<(), End> {
        let mut scanner = DataScanner::new(self.shared.options.rejects_nul);
        let started_at = self.shared.clock.monotonic();
        loop {
            self.await_content(started_at).await?;
            let input = self.connection.unread();
            let counted = scanner.bytes_written();
            let progress = scanner.scan(input, body.room_for(input.len())).map_err(End::BrokenContent)?;
            body.count(scanner.bytes_written() - counted);
            match progress {
                DataProgress::NeedsMore => {
                    let length = input.len();
                    self.connection.consume(length);
                }
                DataProgress::Complete { consumed } => {
                    self.connection.consume(consumed);
                    return Ok(());
                }
            }
        }
    }

    async fn read_chunks(&mut self, first: Chunk, body: &mut Body) -> Result<(), Halt> {
        let mut line_endings = LineEndingCheck::new(self.shared.options.rejects_nul);
        let started_at = self.shared.clock.monotonic();
        let mut chunk = first;
        loop {
            body.count(chunk.size);
            self.read_chunk(chunk.size, body, &mut line_endings, started_at).await?;
            if chunk.is_last {
                if body.refusal().is_none() {
                    line_endings.finish().map_err(End::BrokenContent)?;
                }

                return Ok(());
            }

            let reply = match body.refusal() {
                Some(refusal) => refusal.reply.clone(),
                None => Reply::new(250, Some("2.0.0"), format!("{} octets received", chunk.size)),
            };
            self.say(&reply);
            chunk = self.next_chunk().await?;
        }
    }

    async fn read_chunk(
        &mut self,
        size: u64,
        body: &mut Body,
        line_endings: &mut LineEndingCheck,
        started_at: Duration,
    ) -> Result<(), End> {
        let mut remaining = size;
        while remaining > 0 {
            self.await_content(started_at).await?;
            let unread = self.connection.unread();
            let length = usize::try_from(remaining).map_or(unread.len(), |remaining| remaining.min(unread.len()));
            let input = &unread[..length];
            if body.refusal().is_none() {
                line_endings.check(input).map_err(End::BrokenContent)?;
                body.append(input);
            }

            self.connection.consume(length);
            remaining -= length as u64;
        }

        Ok(())
    }

    async fn next_chunk(&mut self) -> Result<Chunk, Halt> {
        loop {
            match self.next_command().await? {
                Ok(Command::Bdat(chunk)) => return Ok(chunk),
                Ok(Command::Noop) => self.say(&replies::OK),
                Ok(Command::Rset) => return Err(Halt::Refused(replies::RESET_OK)),
                Ok(Command::Quit) => return Err(Halt::End(End::Saying(replies::BYE))),
                Err(error @ CommandError::UnknownChunkSize) => return Err(Halt::End(End::Saying(error.reply()))),
                Ok(_) | Err(_) => return Err(Halt::Refused(replies::BAD_SEQUENCE)),
            }
        }
    }

    async fn await_content(&mut self, started_at: Duration) -> Result<(), End> {
        let options = &self.shared.options;
        let time_left = options.max_data_duration.saturating_sub(self.shared.clock.elapsed_since(started_at));
        if time_left.is_zero() {
            return Err(End::Saying(replies::TIMEOUT));
        }

        if self.connection.unread().is_empty() {
            self.connection.read_more(options.data_timeout.min(time_left)).await?;
        }

        Ok(())
    }

    fn abandoned(&mut self, body: &Body, end: End) -> End {
        self.report_refusal(body, &end.reply().unwrap_or(replies::TIMEOUT));
        end
    }

    fn report_refusal(&mut self, body: &Body, reply: &Reply) {
        if !body.refusal().is_some_and(|refusal| refusal.is_known_to_handler) {
            self.handler.message_refused(&self.session, reply);
        }
    }

    async fn finish_message(&mut self, body: Body) -> Result<(), End> {
        let (content, memory) = match body.into_content() {
            Ok(content) => content,
            Err(refusal) => {
                metrics::REJECTED_MESSAGES.add(1);
                if !refusal.is_known_to_handler {
                    self.handler.message_refused(&self.session, &refusal.reply);
                }

                self.end_transaction();
                self.say(&refusal.reply);
                return Ok(());
            }
        };
        let size = content.len() as u64;
        let received_at = self.shared.clock.now();
        let envelope = self.end_transaction();
        let host_name = &self.shared.options.host_name;
        let received_header = received_header::build(&self.session, host_name, &envelope.recipients, received_at);
        let message = Message { envelope, received_header, body: Bytes::from(content), received_at, memory };
        let started_at = self.shared.clock.monotonic();
        let receipt = self.handler.receive(&self.session, message);
        let reply = unless_stopping(&mut self.phase, receipt).await?;
        metrics::TRANSACTION_DURATION.record(self.shared.clock.elapsed_since(started_at).as_secs_f64());
        if reply.is_positive_completion() {
            metrics::MESSAGES.add(1);
            metrics::BYTES.add(size);
            self.message_count += 1;
        } else {
            metrics::REJECTED_MESSAGES.add(1);
        }

        self.say(&reply);
        Ok(())
    }
}
