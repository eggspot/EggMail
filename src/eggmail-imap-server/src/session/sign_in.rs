use std::net::IpAddr;

use eggmail_core::{MemoryShare, ServerPhase as Phase};
use eggmail_smtp_protocol::PlainCredentials;
use eggmail_smtp_protocol::sasl::decode_base64;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use super::{CAPABILITIES, LOGGED_OUT, MAX_BAD_COMMANDS};
use crate::command::{Command, Request};
use crate::connection::{Connection, End, ReadLimits, Received, unless_stopping};
use crate::metrics;
use crate::parser::parse;
use crate::response::Outcome;
use crate::server::Common;
use crate::service::{ImapService, SignInRefusal};

const CAPABILITIES_BEFORE: &str = "IMAP4rev1 SASL-IR LITERAL+ ID ENABLE AUTH=PLAIN";
const LIMITS: ReadLimits = ReadLimits { max_command: 8 * 1024, max_literal: 1024, max_message: None };
const CANCELLED: &[u8] = b"*";
const EMPTY_RESPONSE: &str = "=";

enum Step<M> {
    Answered(Outcome),
    SignedIn(M),
}

pub(super) async fn sign_in<S: ImapService>(
    common: &Common,
    service: &S,
    connection: &mut Connection,
    memory: &MemoryShare,
    client: IpAddr,
    phase: &mut watch::Receiver<Phase>,
) -> Result<S::Mailbox, End> {
    let mut visitor = Visitor { common, service, connection, memory, client, phase, failures: 0, bad_commands: 0 };
    timeout(common.options.sign_in_timeout, visitor.sign_in())
        .await
        .unwrap_or(Err(End::Saying("Signing in took too long")))
}

struct Visitor<'c, S> {
    common: &'c Common,
    service: &'c S,
    connection: &'c mut Connection,
    memory: &'c MemoryShare,
    client: IpAddr,
    phase: &'c mut watch::Receiver<Phase>,
    failures: usize,
    bad_commands: usize,
}

impl<S: ImapService> Visitor<'_, S> {
    async fn sign_in(&mut self) -> Result<S::Mailbox, End> {
        let options = &self.common.options;
        let (host, product) = (&options.host_name, &options.product_name);
        self.connection.say(&format!("* OK [CAPABILITY {CAPABILITIES_BEFORE}] {host} {product} is ready"));
        loop {
            let time_limit = self.common.options.sign_in_timeout;
            let received = self.connection.read_command(&LIMITS, self.memory, time_limit).await?;
            metrics::COMMANDS.add(1);
            let request = match received {
                Received::Refused { tag, outcome } => {
                    self.connection.answer(&tag, &outcome);
                    continue;
                }
                Received::Command { line, .. } => parse(line),
            };
            let (tag, step) = match request {
                Ok(Request { tag, command }) => {
                    let step = self.obey(&tag, command).await?;
                    (tag, step)
                }
                Err(error) => {
                    (error.tag.unwrap_or_else(|| "*".to_owned()), Step::Answered(Outcome::bad(error.reason)))
                }
            };
            let outcome = match step {
                Step::SignedIn(mailbox) => {
                    let outcome = Outcome::ok("Signed in").with_code(format!("CAPABILITY {CAPABILITIES}"));
                    self.connection.answer(&tag, &outcome);
                    return Ok(mailbox);
                }
                Step::Answered(outcome) => outcome,
            };
            self.connection.answer(&tag, &outcome);
            self.count(&outcome)?;
        }
    }

    fn count(&mut self, outcome: &Outcome) -> Result<(), End> {
        if self.failures >= self.common.options.max_failed_sign_ins {
            return Err(End::Saying("Too many failed attempts to sign in"));
        }

        if outcome.is_bad() {
            metrics::BAD_COMMANDS.add(1);
            self.bad_commands += 1;
        }

        if self.bad_commands >= MAX_BAD_COMMANDS { Err(End::Saying("Too many bad commands")) } else { Ok(()) }
    }

    async fn obey(&mut self, tag: &str, command: Command) -> Result<Step<S::Mailbox>, End> {
        Ok(Step::Answered(match command {
            Command::Capability => {
                self.connection.say(&format!("* CAPABILITY {CAPABILITIES_BEFORE}"));
                Outcome::ok("These are the capabilities")
            }
            Command::Noop => Outcome::ok("Done"),
            Command::Identify => {
                self.connection.say(&format!("* ID (\"name\" \"{}\")", self.common.options.product_name));
                Outcome::ok("Nice to meet you")
            }
            Command::Logout => {
                self.connection.say(&format!("* BYE {LOGGED_OUT}"));
                self.connection.answer(tag, &Outcome::ok(LOGGED_OUT));
                self.connection.flush().await?;
                return Err(End::Disconnected);
            }
            Command::StartTls => Outcome::bad("The connection is encrypted already"),
            Command::Login { user_name, password } => {
                let credentials = PlainCredentials { authorization_id: String::new(), user_name, password };
                return self.check(credentials).await;
            }
            Command::Authenticate { mechanism, initial_response } if mechanism == "PLAIN" => {
                return self.read_credentials(initial_response).await;
            }
            Command::Authenticate { .. } => Outcome::no("Only PLAIN is offered here").with_code("CANNOT"),
            _ => Outcome::bad("Sign in first"),
        }))
    }

    async fn read_credentials(&mut self, initial_response: Option<String>) -> Result<Step<S::Mailbox>, End> {
        let response = match initial_response {
            Some(response) if response == EMPTY_RESPONSE => String::new(),
            Some(response) => response,
            None => {
                self.connection.say("+ ");
                let time_limit = self.common.options.sign_in_timeout;
                let line = self.connection.read_line(LIMITS.max_command, time_limit).await?;
                let line = line.trim_ascii_end();
                if line == CANCELLED {
                    return Ok(Step::Answered(Outcome::bad("Signing in was cancelled")));
                }

                String::from_utf8_lossy(line).into_owned()
            }
        };
        match decode_base64(&response).and_then(|response| PlainCredentials::parse(&response)) {
            Some(credentials) => self.check(credentials).await,
            None => Ok(Step::Answered(Outcome::bad("The credentials cannot be read"))),
        }
    }

    async fn check(&mut self, credentials: PlainCredentials) -> Result<Step<S::Mailbox>, End> {
        let is_for_someone_else = !credentials.authorization_id.is_empty()
            && !credentials.authorization_id.eq_ignore_ascii_case(&credentials.user_name);
        if is_for_someone_else {
            self.failures += 1;
            let outcome = Outcome::no("You may sign in for yourself only").with_code("AUTHORIZATIONFAILED");
            return Ok(Step::Answered(outcome));
        }

        let signing_in = self.service.sign_in(self.client, credentials);
        let refusal = match unless_stopping(self.phase, signing_in).await? {
            Ok(mailbox) => return Ok(Step::SignedIn(mailbox)),
            Err(refusal) => refusal,
        };
        Ok(Step::Answered(match refusal {
            SignInRefusal::Unavailable => {
                Outcome::no("Signing in is not possible right now").with_code("UNAVAILABLE")
            }
            SignInRefusal::TooManyAttempts => {
                self.failures = self.common.options.max_failed_sign_ins;
                Outcome::no("Too many failed attempts, try again later").with_code("AUTHENTICATIONFAILED")
            }
            SignInRefusal::WrongCredentials => {
                metrics::AUTH_FAILURES.add(1);
                self.failures += 1;
                sleep(self.common.options.sign_in_failure_delay).await;
                Outcome::no("The address or the app password is not right").with_code("AUTHENTICATIONFAILED")
            }
        }))
    }
}
