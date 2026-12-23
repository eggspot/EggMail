use std::collections::HashSet;
use std::net::IpAddr;
use std::time::Duration;

use eggmail_core::{AbortSignal, EmailAddress};
use eggmail_dkim::DkimError;
use eggmail_policy::{RouteResult, SmtpStage};
use eggmail_smtp_client::{
    ClientError, ClientErrorKind, Outcome, SendReport, SmtpConnection, Stage, Target, TlsSession,
};
use eggmail_smtp_protocol::Reply;
use eggmail_tls::TlsPolicyKind;

use crate::outgoing_message::{Fit, OutgoingMessage, Transmittable};
use crate::services::DeliveryServices;

#[derive(Debug)]
pub(crate) enum Verdict {
    Reported { report: SendReport, refused_recipients: Vec<(EmailAddress, Reply)> },
    Answered(Reply),
    Aborted,
}

#[derive(Debug)]
pub(crate) struct Attempted {
    pub(crate) result: RouteResult,
    pub(crate) verdict: Verdict,
    pub(crate) stage: SmtpStage,
    pub(crate) mx_host: Option<String>,
    pub(crate) route: Option<String>,
    pub(crate) tls: Option<TlsSession>,
    pub(crate) policy: Option<TlsPolicyKind>,
    pub(crate) fell_back_to_plaintext: bool,
    pub(crate) was_message_sent: bool,
    pub(crate) duration: Duration,
    pub(crate) rest: Option<Box<RestOfRecipients>>,
}

#[derive(Debug)]
pub(crate) struct RestOfRecipients {
    pub(crate) recipients: HashSet<EmailAddress>,
    pub(crate) attempted: Attempted,
}

impl Attempted {
    fn new(result: RouteResult, stage: SmtpStage, verdict: Verdict) -> Self {
        Self {
            result,
            verdict,
            stage,
            mx_host: None,
            route: None,
            tls: None,
            policy: None,
            fell_back_to_plaintext: false,
            was_message_sent: false,
            duration: Duration::ZERO,
            rest: None,
        }
    }

    pub(crate) fn answered(result: RouteResult, stage: SmtpStage, reply: Reply) -> Self {
        Self::new(result, stage, Verdict::Answered(reply))
    }

    pub(crate) fn before_connecting(result: RouteResult, reply: Reply) -> Self {
        Self::answered(result, SmtpStage::Connect, reply)
    }

    pub(crate) fn aborted(was_message_sent: bool) -> Self {
        let aborted = Self::new(RouteResult::ConnectionDropped, SmtpStage::Data, Verdict::Aborted);
        Self { was_message_sent, ..aborted }
    }

    pub(crate) fn is_aborted(&self) -> bool {
        matches!(self.verdict, Verdict::Aborted)
    }
}

pub(crate) struct Transmission {
    pub(crate) attempted: Attempted,
    pub(crate) sending_address: Option<IpAddr>,
    pub(crate) tls_error: Option<ClientErrorKind>,
    pub(crate) is_refused_for_capability: bool,
    pub(crate) failed_at_greeting: bool,
}

impl Transmission {
    fn of(attempted: Attempted, sending_address: Option<IpAddr>) -> Self {
        Self {
            attempted,
            sending_address,
            tls_error: None,
            is_refused_for_capability: false,
            failed_at_greeting: false,
        }
    }

    pub(crate) fn may_have_broken_start_tls(&self) -> bool {
        let is_upgrade_broken = |error: &ClientErrorKind| {
            matches!(error, ClientErrorKind::HandshakeFailed { .. } | ClientErrorKind::DataBeforeHandshake)
        };
        self.tls_error.as_ref().is_some_and(is_upgrade_broken)
    }
}

pub(crate) async fn transmit(
    services: &DeliveryServices,
    target: &Target,
    host: &str,
    message: &OutgoingMessage,
    recipients: &[EmailAddress],
    abort: &AbortSignal,
) -> Transmission {
    let started = services.clock.monotonic();
    let address = target.address;
    services.debug(|| format!("connect {host} [{}]:{}", address.ip(), address.port()));
    let mut transmission = match abort.unless_requested(services.pool.rent(target)).await {
        None => Transmission::of(Attempted::aborted(false), None),
        Some(Err(error)) => {
            services.debug(|| format!("no session with {host} [{}]: {error}", address.ip()));
            of_failed_session(error)
        }
        Some(Ok(connection)) => converse(services, connection, host, message, recipients, abort).await,
    };
    transmission.attempted.duration = services.clock.elapsed_since(started);
    transmission.attempted.mx_host = Some(host.to_owned());
    transmission
}

async fn converse(
    services: &DeliveryServices,
    mut connection: SmtpConnection,
    host: &str,
    message: &OutgoingMessage,
    recipients: &[EmailAddress],
    abort: &AbortSignal,
) -> Transmission {
    let sending_address = connection.local_address();
    let tls = Some(connection.tls().clone());
    let transmittable = match message.fit_to(connection.capabilities(), recipients) {
        Ok(Fit::Sendable(transmittable)) => transmittable,
        Ok(Fit::Refused(reply)) => {
            services.debug(|| format!("{host} cannot take the message: {reply}"));
            services.pool.give_back(connection).await;
            let refused = Attempted::answered(RouteResult::PermanentReply, SmtpStage::MailFrom, reply);
            return Transmission {
                is_refused_for_capability: true,
                ..Transmission::of(Attempted { tls, ..refused }, sending_address)
            };
        }
        Err(error) => {
            services.pool.give_back(connection).await;
            return Transmission::of(Attempted { tls, ..not_signed(&error) }, sending_address);
        }
    };
    let Transmittable { envelope, message, refused_recipients } = transmittable;
    services.debug(|| format!("send {} recipient(s) via {host}", envelope.recipients.len()));
    let sent = abort.unless_requested(connection.send(&envelope, &message)).await;
    let was_message_sent = connection.end_of_data_started();
    let attempted = match sent {
        None => Attempted::aborted(was_message_sent),
        Some(Err(error)) => {
            services.debug(|| format!("connection with {host} failed: {error}"));
            Attempted { was_message_sent, ..dropped(RouteResult::ConnectionDropped, &error) }
        }
        Some(Ok(report)) => {
            services.debug(|| format!("sent via {host}: delivered={} {:?}", report.is_delivered(), report.outcome));
            services.pool.give_back(connection).await;
            let result = result_of(&report);
            let verdict = Verdict::Reported { report, refused_recipients };
            Attempted { was_message_sent, ..Attempted::new(result, SmtpStage::EndOfData, verdict) }
        }
    };
    Transmission::of(Attempted { tls, ..attempted }, sending_address)
}

fn not_signed(error: &DkimError) -> Attempted {
    let reply = Reply::new(451, Some("4.3.0"), format!("the message could not be signed: {error}"));
    Attempted::answered(RouteResult::TemporaryReply, SmtpStage::MailFrom, reply)
}

fn of_failed_session(error: ClientError) -> Transmission {
    let sending_address = error.local_address;
    let failed_at_greeting = error.stage == Stage::Greeting;
    let attempted = match (&error.kind, error.stage) {
        (kind, _) if is_tls_problem(kind) => {
            let reply = Reply::new(451, Some("4.7.5"), format!("TLS negotiation failed: {error}"));
            let attempted = Attempted::answered(RouteResult::TlsPolicyFailure, SmtpStage::Handshake, reply);
            let attempted = Attempted { tls: Some(session_of_failed_tls(kind)), ..attempted };
            let transmission = Transmission::of(attempted, sending_address);
            return Transmission { tls_error: Some(error.kind), ..transmission };
        }
        (ClientErrorKind::Refused(reply), Stage::Authentication) => {
            let text = format!("relay authentication failed, will retry: {}", reply.joined_lines(" "));
            let reply = Reply::new(454, Some("4.7.0"), text);
            Attempted::answered(RouteResult::TemporaryReply, SmtpStage::Handshake, reply)
        }
        (ClientErrorKind::Refused(reply), stage) => {
            Attempted::answered(result_of_refusal(reply), policy_stage(stage), reply.clone())
        }
        (ClientErrorKind::InvalidReply, _) => {
            let reply = Reply::new(421, Some("4.4.1"), format!("connection failed: {error}"));
            Attempted::before_connecting(RouteResult::ConnectRefused, reply)
        }
        (ClientErrorKind::TimedOut, Stage::Connect) => dropped(RouteResult::ConnectTimeout, &error),
        (_, Stage::Connect) => dropped(RouteResult::ConnectRefused, &error),
        _ => dropped(RouteResult::ConnectionDropped, &error),
    };
    Transmission { failed_at_greeting, ..Transmission::of(attempted, sending_address) }
}

fn is_tls_problem(kind: &ClientErrorKind) -> bool {
    matches!(
        kind,
        ClientErrorKind::StartTlsNotOffered
            | ClientErrorKind::StartTlsRefused(_)
            | ClientErrorKind::DataBeforeHandshake
            | ClientErrorKind::HandshakeFailed { .. }
            | ClientErrorKind::CredentialsNeedTls
    )
}

fn session_of_failed_tls(kind: &ClientErrorKind) -> TlsSession {
    let was_offered = !matches!(kind, ClientErrorKind::StartTlsNotOffered | ClientErrorKind::CredentialsNeedTls);
    let peer = match kind {
        ClientErrorKind::HandshakeFailed { peer, .. } => peer.as_deref().cloned(),
        _ => None,
    };
    TlsSession { peer, was_offered, ..TlsSession::default() }
}

fn dropped(result: RouteResult, error: &ClientError) -> Attempted {
    let what = if matches!(error.kind, ClientErrorKind::TimedOut) { "timed out" } else { "connection lost" };
    let reply = Reply::new(421, Some("4.4.2"), format!("{what}: {error}"));
    Attempted::answered(result, policy_stage(error.stage), reply)
}

fn result_of_refusal(reply: &Reply) -> RouteResult {
    if reply.is_permanent_failure() { RouteResult::PermanentReply } else { RouteResult::TemporaryReply }
}

fn result_of(report: &SendReport) -> RouteResult {
    if report.is_delivered() {
        return RouteResult::Delivered;
    }

    let is_refused_for_good = match &report.outcome {
        Outcome::NotSent(_) => true,
        Outcome::SenderRefused(reply) | Outcome::DataRefused(reply) | Outcome::Answered(reply) => {
            reply.is_permanent_failure()
        }
        Outcome::NoRecipientAccepted => false,
    };
    let refuses_everyone = !report.recipients.is_empty()
        && report.recipients.iter().all(|recipient| recipient.reply.is_permanent_failure());
    if is_refused_for_good || refuses_everyone { RouteResult::PermanentReply } else { RouteResult::TemporaryReply }
}

fn policy_stage(stage: Stage) -> SmtpStage {
    match stage {
        Stage::Connect => SmtpStage::Connect,
        Stage::Greeting | Stage::Hello | Stage::StartTls | Stage::Authentication => SmtpStage::Handshake,
        Stage::Sender => SmtpStage::MailFrom,
        Stage::Recipient => SmtpStage::RcptTo,
        Stage::Data => SmtpStage::Data,
        Stage::EndOfData | Stage::Idle => SmtpStage::EndOfData,
    }
}
