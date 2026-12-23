use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eggmail_smtp_protocol::Reply;
use eggmail_testkit::Random;
use rustls::ClientConfig;
use tokio::time::{Instant, sleep, timeout};

use crate::load::Run;
use crate::load::client::{Client, ClientError, tls_of_any_server};
use crate::load::message::NumberedMessage;
use crate::load::options::{Amount, LoadOptions};
use crate::load::pace::Pace;

const MOST_FRUITLESS_SESSIONS: usize = 20;
const FIRST_PAUSE: Duration = Duration::from_millis(250);
const LONGEST_PAUSE: Duration = Duration::from_secs(2);
const MOST_REFUSALS_SHOWN: u64 = 40;
const SESSION_LIMIT_CODE: u16 = 421;
const SESSION_LIMIT_TEXT: &str = "Too many messages";

pub(crate) struct Turns {
    left: Option<AtomicU64>,
    next_sequence: AtomicU64,
}

impl Turns {
    pub(crate) fn new(amount: Amount, first_sequence: u64) -> Self {
        let left = match amount {
            Amount::Messages(messages) => Some(AtomicU64::new(messages)),
            Amount::Duration(_) => None,
        };
        Self { left, next_sequence: AtomicU64::new(first_sequence) }
    }

    fn take(&self) -> bool {
        self.left.as_ref().is_none_or(|left| {
            left.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(1)).is_ok()
        })
    }

    fn give_back(&self) {
        if let Some(left) = &self.left {
            left.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn next_sequence(&self) -> u64 {
        self.next_sequence.fetch_add(1, Ordering::Relaxed)
    }
}

struct Envelope {
    recipients: Vec<String>,
    pipelined: String,
}

impl Envelope {
    fn new(sender: &str, options: &LoadOptions, domain: &str) -> Self {
        let recipients: Vec<String> =
            (0..options.recipients).map(|index| format!("RCPT TO:<rcpt{index}@{domain}>\r\n")).collect();
        let pipelined = format!("{sender}{}DATA\r\n", recipients.concat());
        Self { recipients, pipelined }
    }
}

pub(crate) struct Worker {
    run: Arc<Run>,
    tls: Arc<ClientConfig>,
    random: Random,
    pace: Option<Pace>,
    sender: String,
    envelopes: Vec<Envelope>,
    messages: Vec<NumberedMessage>,
}

impl Worker {
    pub(crate) fn new(index: usize, run: Arc<Run>) -> Result<Self, rustls::Error> {
        let options = &run.options;
        let sender = format!("MAIL FROM:<{}>\r\n", options.sender);
        let domains = options.recipient_domains.iter();
        Ok(Self {
            tls: tls_of_any_server()?,
            random: Random::new(index as u64 * 7919 + 17),
            pace: options.messages_per_second.map(|rate| Pace::new(rate, options.connections, index)),
            envelopes: domains.map(|domain| Envelope::new(&sender, options, domain)).collect(),
            messages: options.sizes.iter().map(|size| NumberedMessage::new(options, size.bytes, index)).collect(),
            sender,
            run,
        })
    }

    pub(crate) async fn run(mut self) {
        let reconnects_after_outages = self.run.options.reconnects_after_outages;
        let mut fruitless_sessions = 0;
        let mut pause = FIRST_PAUSE;
        while !self.is_over() && (reconnects_after_outages || fruitless_sessions < MOST_FRUITLESS_SESSIONS) {
            let accepted_before = self.run.tally.accepted();
            let Err(error) = self.run_session().await else {
                return;
            };
            self.count(&error);
            let is_fruitless = self.run.tally.accepted() == accepted_before;
            fruitless_sessions = if is_fruitless { fruitless_sessions + 1 } else { 0 };
            if reconnects_after_outages {
                pause = if is_fruitless { (pause * 2).min(LONGEST_PAUSE) } else { FIRST_PAUSE };
                sleep(pause).await;
            }
        }
    }

    fn is_over(&self) -> bool {
        self.run.deadline().is_some_and(|deadline| Instant::now() >= deadline)
    }

    async fn run_session(&mut self) -> Result<(), ClientError> {
        let run = Arc::clone(&self.run);
        let mut client = in_time(&run.options, Client::connect(&run.options, &self.tls)).await?;
        while !self.is_over() && run.turns.take() {
            if let Some(pace) = &mut self.pace {
                pace.wait().await;
            }

            if let Err(error) = in_time(&run.options, self.send_message(&mut client)).await {
                if is_session_limit(&error) {
                    run.turns.give_back();
                }

                return Err(error);
            }
        }

        in_time(&run.options, client.send(b"QUIT\r\n")).await
    }

    async fn send_message(&mut self, client: &mut Client) -> Result<(), ClientError> {
        let run = Arc::clone(&self.run);
        let size = self.pick_size();
        let sequence = run.turns.next_sequence();
        let domain = (sequence % self.envelopes.len() as u64) as usize;
        let envelope = &self.envelopes[domain];
        let started = Instant::now();
        if run.options.pipelining {
            client.send(envelope.pipelined.as_bytes()).await?;
            for _ in 0..=envelope.recipients.len() {
                client.expect(250).await?;
            }

            client.expect(354).await?;
        } else {
            client.command(self.sender.as_bytes(), 250).await?;
            for recipient in &envelope.recipients {
                client.command(recipient.as_bytes(), 250).await?;
            }

            client.command(b"DATA\r\n", 354).await?;
        }

        let message = &mut self.messages[size];
        client.send(message.numbered(sequence)).await?;
        let reply = client.command(b".\r\n", 250).await?;
        run.tally.count_accepted(message.len(), started.elapsed());
        Ok(run.acknowledgements.record(sequence, message.len(), &reply)?)
    }

    fn pick_size(&mut self) -> usize {
        let sizes = &self.run.options.sizes;
        let mut roll = self.random.below(sizes.iter().map(|size| size.weight).sum());
        for (index, size) in sizes.iter().enumerate() {
            if roll < size.weight {
                return index;
            }

            roll -= size.weight;
        }

        0
    }

    fn count(&self, error: &ClientError) {
        let tally = &self.run.tally;
        match error {
            error if is_session_limit(error) => tally.count_session_limit_close(),
            ClientError::Refused(reply) if is_refusal(reply) => {
                if tally.count_rejected() <= MOST_REFUSALS_SHOWN {
                    eprintln!("refused by the server: {reply}");
                }
            }
            ClientError::Refused(_) | ClientError::Broken(_) => tally.count_connection_error(),
        }
    }
}

fn is_refusal(reply: &Reply) -> bool {
    reply.code() >= 400
}

fn is_session_limit(error: &ClientError) -> bool {
    matches!(error, ClientError::Refused(reply)
        if reply.code() == SESSION_LIMIT_CODE && reply.joined_lines(" ").contains(SESSION_LIMIT_TEXT))
}

async fn in_time<T>(
    options: &LoadOptions,
    work: impl Future<Output = Result<T, ClientError>>,
) -> Result<T, ClientError> {
    match options.io_timeout {
        None => work.await,
        Some(limit) => match timeout(limit, work).await {
            Ok(finished) => finished,
            Err(_) => Err(io::Error::from(io::ErrorKind::TimedOut).into()),
        },
    }
}
