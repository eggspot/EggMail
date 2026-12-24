use eggmail_core::EmailAddress;
use eggmail_smtp_protocol::{DotStuffer, LineEndingCheck, Reply, xtext};
use tokio::time::timeout;

use crate::connection::{CLOSING_CODE, SmtpConnection};
use crate::error::{ClientError, ClientErrorKind, Stage};

const BLOCK_SIZE: usize = 64 * 1024;
const SMALLEST_CHUNK: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    pub sender: EmailAddress,
    pub recipients: Vec<EmailAddress>,
    pub needs_smtp_utf8: bool,
    pub has_eight_bit_content: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFailure {
    MessageTooLarge,
    SmtpUtf8NotOffered,
    EightBitNotOffered,
    MalformedMessage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipientReply {
    pub recipient: EmailAddress,
    pub reply: Reply,
}

impl RecipientReply {
    pub fn is_accepted(&self) -> bool {
        self.reply.is_positive_completion()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    NotSent(LocalFailure),
    SenderRefused(Reply),
    NoRecipientAccepted,
    DataRefused(Reply),
    Answered(Reply),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendReport {
    pub recipients: Vec<RecipientReply>,
    pub outcome: Outcome,
}

impl SendReport {
    pub fn is_delivered(&self) -> bool {
        matches!(&self.outcome, Outcome::Answered(reply) if reply.is_positive_completion())
    }
}

struct Ending {
    outcome: Outcome,
    is_in_step: bool,
}

impl Ending {
    fn out_of_step(outcome: Outcome) -> Self {
        Self { outcome, is_in_step: false }
    }

    fn after(reply: Reply, outcome: impl FnOnce(Reply) -> Outcome) -> Self {
        let is_in_step = !is_closing(&reply);
        Self { outcome: outcome(reply), is_in_step }
    }
}

fn is_closing(reply: &Reply) -> bool {
    reply.code() == CLOSING_CODE
}

impl SmtpConnection {
    pub async fn send(&mut self, envelope: &Envelope, message: &[u8]) -> Result<SendReport, ClientError> {
        self.end_of_data_started = false;
        if let Some(failure) = self.local_failure(envelope, message) {
            return Ok(SendReport { recipients: Vec::new(), outcome: Outcome::NotSent(failure) });
        }

        self.is_in_step = false;
        let mut recipients = Vec::with_capacity(envelope.recipients.len());
        let time_limit = self.options.time_for_message(message.len());
        let exchanged = timeout(time_limit, self.exchange(envelope, message, &mut recipients)).await;
        let ending = exchanged.unwrap_or_else(|_| {
            let stage = if self.end_of_data_started { Stage::EndOfData } else { Stage::Data };
            Err(ClientError::new(stage, ClientErrorKind::TimedOut))
        })?;
        self.is_in_step = ending.is_in_step && !self.channel.has_unread();
        Ok(SendReport { recipients, outcome: ending.outcome })
    }

    fn uses_chunks(&self) -> bool {
        self.options.prefers_chunking && self.capabilities.chunking
    }

    fn local_failure(&self, envelope: &Envelope, message: &[u8]) -> Option<LocalFailure> {
        let size_limit = self.capabilities.max_message_size.filter(|limit| *limit > 0);
        if size_limit.is_some_and(|limit| message.len() as u64 > limit) {
            return Some(LocalFailure::MessageTooLarge);
        }

        if envelope.needs_smtp_utf8 && !self.capabilities.smtp_utf8 {
            return Some(LocalFailure::SmtpUtf8NotOffered);
        }

        if envelope.has_eight_bit_content && !self.capabilities.eight_bit_mime {
            return Some(LocalFailure::EightBitNotOffered);
        }

        (self.uses_chunks() && !has_only_complete_line_breaks(message)).then_some(LocalFailure::MalformedMessage)
    }

    async fn exchange(
        &mut self,
        envelope: &Envelope,
        message: &[u8],
        recipients: &mut Vec<RecipientReply>,
    ) -> Result<Ending, ClientError> {
        let command_timeout = self.options.command_timeout;
        let data_start_timeout = self.options.data_start_timeout;
        let uses_chunks = self.uses_chunks();
        let is_pipelined = self.options.uses_pipelining && self.capabilities.pipelining;
        self.write_sender(envelope, message.len());
        if is_pipelined {
            envelope.recipients.iter().for_each(|recipient| self.write_recipient(recipient));
            if !uses_chunks {
                self.channel.write_line("DATA");
            }
        }

        let sender_reply = self.channel.next_reply(Stage::Sender, command_timeout).await?;
        let is_sender_accepted = sender_reply.is_positive_completion();
        if is_closing(&sender_reply) || !(is_sender_accepted || is_pipelined) {
            return Ok(Ending::after(sender_reply, Outcome::SenderRefused));
        }

        for recipient in &envelope.recipients {
            if !is_pipelined {
                self.write_recipient(recipient);
            }

            let reply = self.channel.next_reply(Stage::Recipient, command_timeout).await?;
            recipients.push(RecipientReply { recipient: recipient.clone(), reply: reply.clone() });
            if is_closing(&reply) {
                return Ok(Ending::after(reply, Outcome::DataRefused));
            }
        }

        let mut data_reply = None;
        if is_pipelined && !uses_chunks {
            let reply = self.channel.next_reply(Stage::Data, data_start_timeout).await?;
            if is_closing(&reply) {
                return Ok(Ending::after(reply, Outcome::DataRefused));
            }

            data_reply = Some(reply);
        }

        let has_data_started = data_reply.as_ref().is_some_and(Reply::is_intermediate);
        if !is_sender_accepted {
            let outcome = Outcome::SenderRefused(sender_reply);
            return Ok(Ending { outcome, is_in_step: !has_data_started });
        }

        if !recipients.iter().any(RecipientReply::is_accepted) {
            if has_data_started {
                return Ok(Ending::out_of_step(Outcome::NoRecipientAccepted));
            }

            self.reset().await?;
            return Ok(Ending { outcome: Outcome::NoRecipientAccepted, is_in_step: self.is_in_step });
        }

        if uses_chunks {
            return self.send_chunks(message).await;
        }

        let data_reply = match data_reply {
            Some(reply) => reply,
            None => {
                self.channel.write_line("DATA");
                self.channel.next_reply(Stage::Data, data_start_timeout).await?
            }
        };
        if !data_reply.is_intermediate() {
            return Ok(Ending::after(data_reply, Outcome::DataRefused));
        }

        self.send_data(message).await
    }

    fn write_sender(&mut self, envelope: &Envelope, message_length: usize) {
        let mut line = format!("MAIL FROM:{}", envelope.sender.to_path());
        if self.capabilities.max_message_size.is_some() {
            line.push_str(&format!(" SIZE={message_length}"));
        }

        if envelope.needs_smtp_utf8 {
            line.push_str(" SMTPUTF8");
        }

        if envelope.has_eight_bit_content {
            line.push_str(" BODY=8BITMIME");
        }

        self.channel.write_line(&line);
    }

    fn write_recipient(&mut self, recipient: &EmailAddress) {
        let mut line = format!("RCPT TO:{}", recipient.to_path());
        if self.capabilities.delivery_reports && !recipient.is_null() && recipient.as_str().is_ascii() {
            line.push_str(" ORCPT=rfc822;");
            line.push_str(&xtext::encode(recipient.as_str()));
        }

        self.channel.write_line(&line);
    }

    async fn send_data(&mut self, message: &[u8]) -> Result<Ending, ClientError> {
        const MALFORMED: Outcome = Outcome::NotSent(LocalFailure::MalformedMessage);
        let mut stuffer = DotStuffer::new();
        for block in message.chunks(BLOCK_SIZE) {
            if stuffer.write(block, &mut self.channel.unsent).is_err() {
                return Ok(Ending::out_of_step(MALFORMED));
            }

            self.channel.flush(Stage::Data, self.options.data_block_timeout).await?;
        }

        if stuffer.finish(&mut self.channel.unsent).is_err() {
            return Ok(Ending::out_of_step(MALFORMED));
        }

        self.end_of_data_started = true;
        let reply = self.channel.next_reply(Stage::EndOfData, self.options.end_of_data_timeout).await?;
        self.count_message();
        Ok(Ending::after(reply, Outcome::Answered))
    }

    async fn send_chunks(&mut self, message: &[u8]) -> Result<Ending, ClientError> {
        let chunk_size = self.options.chunk_size.max(SMALLEST_CHUNK);
        let mut rest = message;
        loop {
            let (chunk, following) = rest.split_at(rest.len().min(chunk_size));
            let is_last = following.is_empty();
            let last = if is_last { " LAST" } else { "" };
            self.channel.write_line(&format!("BDAT {}{last}", chunk.len()));
            self.channel.unsent.extend_from_slice(chunk);
            if is_last {
                self.end_of_data_started = true;
                let reply = self.channel.next_reply(Stage::EndOfData, self.options.end_of_data_timeout).await?;
                self.count_message();
                return Ok(Ending::after(reply, Outcome::Answered));
            }

            let reply = self.channel.next_reply(Stage::Data, self.options.data_block_timeout).await?;
            if !reply.is_positive_completion() {
                return Ok(Ending::out_of_step(Outcome::DataRefused(reply)));
            }

            rest = following;
        }
    }
}

fn has_only_complete_line_breaks(message: &[u8]) -> bool {
    let mut check = LineEndingCheck::new(true);
    check.check(message).is_ok() && check.finish().is_ok()
}
