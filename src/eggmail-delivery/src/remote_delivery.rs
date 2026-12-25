use std::net::SocketAddr;
use std::time::Duration;

use eggmail_core::{AbortSignal, EmailAddress, LogLevel, SecretError, SecretPurpose};
use eggmail_dns::{MailExchanger, MxResolution, MxStatus};
use eggmail_policy::{RouteResult, RouteStep, SmtpStage};
use eggmail_smtp_client::{Credentials, Target, TlsStart};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::RelayRoute;
use eggmail_tls::{TlsDecision, TlsRequirements};
use time::OffsetDateTime;

use crate::options::DeliveryOptions;
use crate::outgoing_message::OutgoingMessage;
use crate::sending_addresses::SendingFrom;
use crate::services::DeliveryServices;
use crate::tls_reports::TlsReports;
use crate::transmission::{Attempted, RestOfRecipients, Transmission, Verdict, transmit};

#[cfg(test)]
mod tests;

const NO_ROUTE_HOLD: Duration = Duration::from_secs(5 * 60);

pub(crate) enum Routed {
    Attempted(Box<Attempted>),
    Held { until: OffsetDateTime, reason: String },
}

#[derive(Clone)]
pub(crate) struct Consignment<'a> {
    pub(crate) sending_domain: Option<&'a str>,
    pub(crate) recipient_domain: &'a str,
    pub(crate) recipients: &'a [EmailAddress],
    pub(crate) message: &'a OutgoingMessage,
    pub(crate) from: Option<SendingFrom>,
    pub(crate) abort: &'a AbortSignal,
}

pub(crate) struct RemoteDelivery {
    services: DeliveryServices,
    options: DeliveryOptions,
    tls_reports: TlsReports,
}

enum HostAnswer {
    Final(Attempted),
    Unusable(Attempted),
    RefusedForCapability(Attempted),
    TookOnlySome { taken: Attempted, left: Vec<(EmailAddress, Reply)> },
}

#[derive(Default)]
struct HostSearch {
    taken_in_part: Option<(Attempted, Vec<EmailAddress>)>,
    failure: Option<Attempted>,
    refusal: Option<(Attempted, String)>,
    was_host_skipped: bool,
}

impl HostSearch {
    fn refused(&mut self, refused: Attempted) {
        let text = match &refused.verdict {
            Verdict::Answered(reply) => reply.joined_lines(" ").into_owned(),
            Verdict::Reported { .. } | Verdict::Aborted => String::new(),
        };
        self.refusal = Some((refused, text));
    }

    fn ending_with(self, last: Attempted) -> Attempted {
        match self.taken_in_part {
            None => last,
            Some((taken, left)) => {
                let rest = RestOfRecipients { recipients: left.into_iter().collect(), attempted: last };
                Attempted { rest: Some(Box::new(rest)), ..taken }
            }
        }
    }

    fn ending_without_an_answer(mut self) -> Attempted {
        let last = match (self.failure.take(), self.refusal.take()) {
            (Some(failure), _) => failure,
            (None, Some((_, text))) if self.was_host_skipped => {
                let text = format!(
                    "the mail host that answered cannot take the message ({text}) and other mail hosts were not \
                    asked in this attempt"
                );
                Attempted::before_connecting(RouteResult::TemporaryReply, Reply::new(451, Some("4.4.1"), text))
            }
            (None, Some((refusal, _))) => refusal,
            (None, None) => Attempted::before_connecting(RouteResult::ConnectRefused, NO_REACHABLE_HOST),
        };
        self.ending_with(last)
    }
}

const NO_REACHABLE_HOST: Reply = Reply::fixed(451, Some("4.4.1"), "no mail host is currently reachable");

impl RemoteDelivery {
    pub(crate) fn new(services: DeliveryServices, options: DeliveryOptions) -> Self {
        let tls_reports = TlsReports::new(services.tls_reports.clone(), &options);
        Self { services, options, tls_reports }
    }

    pub(crate) async fn deliver(&self, consignment: &Consignment<'_>) -> Routed {
        let routes = &self.services.routes;
        let plan = routes.plan(consignment.sending_domain, consignment.recipient_domain);
        let mut last = None;
        for step in plan.steps.iter().filter(|step| routes.may_begin(step)) {
            let attempted = match step {
                RouteStep::Direct => self.deliver_directly(consignment).await,
                RouteStep::Relay(relay) => match credentials_of(&self.services, relay) {
                    Ok(credentials) => self.relay(consignment, relay, credentials).await,
                    Err(error) => return self.held_for_relay_password(relay, error),
                },
            };
            let result = attempted.result;
            routes.report(step, result);
            let attempted = by_route(attempted, step.name());
            if attempted.is_aborted() || !result.is_connect_failure() {
                return Routed::Attempted(Box::new(attempted));
            }

            last = Some(attempted);
        }

        last.map_or_else(
            || Routed::Held {
                until: plan.retry_not_before.unwrap_or_else(|| self.services.clock.now() + NO_ROUTE_HOLD),
                reason: "no usable delivery route".to_owned(),
            },
            |attempted| Routed::Attempted(Box::new(attempted)),
        )
    }

    async fn deliver_directly(&self, consignment: &Consignment<'_>) -> Attempted {
        let Consignment { recipient_domain, abort, .. } = *consignment;
        let Some(mx) = abort.unless_requested(self.services.mx.resolve(recipient_domain)).await else {
            return Attempted::aborted(false);
        };
        if let Some(unusable) = self.without_mail_hosts(recipient_domain, &mx) {
            return unusable;
        }

        let preferences = self.services.tls_policies.preferences_for(recipient_domain);
        let policy = self.services.tls.for_domain(recipient_domain, preferences);
        let Some(policy) = abort.unless_requested(policy).await else {
            return Attempted::aborted(false);
        };
        let mut search = HostSearch::default();
        let mut recipients = consignment.recipients.to_vec();
        let mut hosts_asked = 0;
        for exchanger in &mx.exchangers {
            let host = exchanger.host.as_str();
            if hosts_asked == self.options.max_mx_hosts_per_attempt {
                search.was_host_skipped = true;
                break;
            }

            if !self.services.routes.may_begin_mx_host(host) {
                search.was_host_skipped = true;
                continue;
            }

            hosts_asked += 1;
            let port = self.options.remote_port.of(host);
            let canonical_domain = mx.canonical_domain.as_deref();
            let decision = self.services.tls.for_host(&policy, host, port, mx.is_authenticated, canonical_domain);
            let Some(decision) = abort.unless_requested(decision).await else {
                return search.ending_with(Attempted::aborted(false));
            };
            if let Some(blocked) = self.blocked_by_policy(&decision, exchanger) {
                search.failure = Some(blocked);
                continue;
            }

            if exchanger.addresses.is_empty() {
                search.was_host_skipped = true;
                continue;
            }

            let remaining = Consignment { recipients: &recipients, ..consignment.clone() };
            let answer = self.deliver_to_host(&remaining, exchanger, port, &decision).await;
            match answer {
                HostAnswer::Final(attempted) => return search.ending_with(attempted),
                HostAnswer::Unusable(failure) => search.failure = Some(failure),
                HostAnswer::RefusedForCapability(refused) => search.refused(refused),
                HostAnswer::TookOnlySome { taken, left } => {
                    recipients = left.iter().map(|(recipient, _)| recipient.clone()).collect();
                    if let Some((_, reply)) = left.into_iter().next() {
                        let refused = Attempted::answered(RouteResult::PermanentReply, SmtpStage::RcptTo, reply);
                        search.refused(Attempted { mx_host: Some(host.to_owned()), ..refused });
                    }

                    search.taken_in_part = Some((taken, recipients.clone()));
                }
            }
        }

        search.ending_without_an_answer()
    }

    fn without_mail_hosts(&self, recipient_domain: &str, mx: &MxResolution) -> Option<Attempted> {
        let explained = |otherwise: &str| mx.detail.clone().unwrap_or_else(|| otherwise.to_owned());
        let (result, code, enhanced_code, text) = match mx.status {
            MxStatus::Resolved => return None,
            MxStatus::NullMx => {
                (RouteResult::PermanentReply, 556, "5.1.10", "domain does not accept mail (null MX)".to_owned())
            }
            MxStatus::NoMailHost | MxStatus::NonExistentDomain => {
                (RouteResult::PermanentReply, 550, "5.1.2", explained("domain has no mail host"))
            }
            MxStatus::TemporaryFailure => {
                let text = explained("temporary DNS failure resolving the mail host");
                (RouteResult::TemporaryReply, 451, "4.4.3", text)
            }
            MxStatus::AddressesRefused => {
                self.warn_about_internal_hosts(recipient_domain);
                let text = format!(
                    "the mail hosts of {recipient_domain} resolve only to internal-network or reserved addresses, \
                    which this server does not deliver to unless Delivery:AllowPrivateMxAddresses is true"
                );
                (RouteResult::TemporaryReply, 451, "4.4.4", text)
            }
        };
        Some(Attempted::before_connecting(result, Reply::new(code, Some(enhanced_code), text)))
    }

    fn warn_about_internal_hosts(&self, recipient_domain: &str) {
        let warning = format!(
            "delivery to {recipient_domain} is held: its mail hosts resolve only to internal-network or reserved \
            addresses, which are refused unless Delivery:AllowPrivateMxAddresses is true"
        );
        self.services.log(LogLevel::Warning, &warning, None);
    }

    fn blocked_by_policy(&self, decision: &TlsDecision, exchanger: &MailExchanger) -> Option<Attempted> {
        let blocked = decision.blocked.as_ref()?;
        self.tls_reports.record_blocked(decision, exchanger.addresses.first().copied());
        let text = format!("TLS policy forbids delivery via {}: {}", exchanger.host, blocked.reason);
        let reply = Reply::new(451, Some("4.7.5"), text);
        let refused = Attempted::before_connecting(RouteResult::TlsPolicyFailure, reply);
        Some(Attempted { mx_host: Some(exchanger.host.clone()), policy: Some(decision.kind), ..refused })
    }

    async fn deliver_to_host(
        &self,
        consignment: &Consignment<'_>,
        exchanger: &MailExchanger,
        port: u16,
        decision: &TlsDecision,
    ) -> HostAnswer {
        let routes = &self.services.routes;
        let host = exchanger.host.as_str();
        let mut unusable = Attempted::before_connecting(RouteResult::ConnectRefused, NO_REACHABLE_HOST);
        let addresses = SendingFrom::reachable_first(consignment.from.as_ref(), &exchanger.addresses, port);
        for address in addresses.into_iter().take(self.options.max_addresses_per_host) {
            let transmission = self.transmit_under_policy(consignment, host, address, decision).await;
            let Transmission { attempted, is_refused_for_capability, failed_at_greeting, .. } = transmission;
            let mut attempted = Attempted { policy: Some(decision.kind), ..attempted };
            if attempted.is_aborted() {
                return HostAnswer::Final(attempted);
            }

            if is_refused_for_capability {
                routes.report_mx_host(host, RouteResult::Delivered);
                return HostAnswer::RefusedForCapability(attempted);
            }

            if attempted.result.is_connect_failure() {
                routes.report_mx_host(host, attempted.result);
                unusable = attempted;
                continue;
            }

            if failed_at_greeting || attempted.result == RouteResult::TlsPolicyFailure {
                routes.report_mx_host(host, RouteResult::TemporaryReply);
                unusable = attempted;
                continue;
            }

            routes.report_mx_host(host, attempted.result);
            return match &mut attempted.verdict {
                Verdict::Reported { refused_recipients, .. } if !refused_recipients.is_empty() => {
                    let left = std::mem::take(refused_recipients);
                    HostAnswer::TookOnlySome { taken: attempted, left }
                }
                _ => HostAnswer::Final(attempted),
            };
        }

        HostAnswer::Unusable(unusable)
    }

    async fn transmit_under_policy(
        &self,
        consignment: &Consignment<'_>,
        host: &str,
        address: SocketAddr,
        decision: &TlsDecision,
    ) -> Transmission {
        let target = Target::new(address, decision.requirements.clone());
        let transmission = self.transmit(consignment, host, &target).await;
        self.report_tls(decision, address, &transmission);
        if !decision.allows_plaintext() || !transmission.may_have_broken_start_tls() {
            return transmission;
        }

        self.services.debug(|| format!("{host} [{}] broke the STARTTLS upgrade; retrying in plaintext", address.ip()));
        let target = Target::new(address, TlsRequirements::disabled(host));
        let mut transmission = self.transmit(consignment, host, &target).await;
        transmission.attempted.fell_back_to_plaintext = true;
        transmission
    }

    fn report_tls(&self, decision: &TlsDecision, address: SocketAddr, transmission: &Transmission) {
        let Transmission { attempted, tls_error, sending_address, .. } = transmission;
        if attempted.is_aborted() || attempted.result.is_connect_failure() {
            return;
        }

        let session = match (tls_error, &attempted.tls) {
            (Some(error), _) => Err(error),
            (None, Some(session)) => Ok(session),
            (None, None) => return,
        };
        self.tls_reports.record_session(decision, address.ip(), *sending_address, session);
    }

    async fn relay(
        &self,
        consignment: &Consignment<'_>,
        relay: &RelayRoute,
        credentials: Option<Credentials>,
    ) -> Attempted {
        let host = relay.host.as_str();
        let Some(resolved) = consignment.abort.unless_requested(self.services.mx.resolve_host(host)).await else {
            return Attempted::aborted(false);
        };
        let text = format!("relay {}: host {host} does not resolve", relay.name);
        let reply = Reply::new(451, Some("4.4.1"), text);
        let mut attempted = Attempted::before_connecting(RouteResult::ConnectRefused, reply);
        for address in resolved.addresses.into_iter().take(self.options.max_addresses_per_host) {
            let (tls, tls_start) = relay_tls(relay);
            let address = SocketAddr::new(address, relay.port);
            let target = Target { tls_start, credentials: credentials.clone(), ..Target::new(address, tls) };
            attempted = self.transmit(consignment, host, &target).await.attempted;
            if attempted.is_aborted() || !attempted.result.is_connect_failure() {
                break;
            }
        }

        attempted
    }

    async fn transmit(&self, consignment: &Consignment<'_>, host: &str, target: &Target) -> Transmission {
        let Consignment { recipients, message, abort, .. } = *consignment;
        let target = SendingFrom::apply(consignment.from.as_ref(), target.clone());
        transmit(&self.services, &target, host, message, recipients, abort).await
    }

    fn held_for_relay_password(&self, relay: &RelayRoute, error: SecretError) -> Routed {
        let name = &relay.name;
        let message = format!(
            "the password of relay {name} cannot be read; its mail is held until the key ring is repaired or the \
            password is replaced"
        );
        self.services.log(LogLevel::Error, &message, Some(&error));
        Routed::Held {
            until: self.services.next_try_after_unreadable_secret(),
            reason: format!("held: the password of relay {name} cannot be read"),
        }
    }
}

fn by_route(attempted: Attempted, route: &str) -> Attempted {
    let rest = attempted.rest.map(|rest| {
        let RestOfRecipients { recipients, attempted } = *rest;
        Box::new(RestOfRecipients { recipients, attempted: by_route(attempted, route) })
    });
    Attempted { route: Some(route.to_owned()), rest, ..attempted }
}

fn credentials_of(services: &DeliveryServices, relay: &RelayRoute) -> Result<Option<Credentials>, SecretError> {
    let user_name = relay.user_name.as_deref().filter(|name| !name.is_empty());
    let password = relay.password_protected.as_deref().filter(|password| !password.is_empty());
    let Some((user_name, password)) = user_name.zip(password) else {
        return Ok(None);
    };

    let password = services.secrets.unprotect(password, SecretPurpose::RelayPassword)?;
    let password = String::from_utf8(password).map_err(|_| SecretError::Damaged)?;
    Ok(Some(Credentials { user_name: user_name.to_owned(), password }))
}

fn relay_tls(relay: &RelayRoute) -> (TlsRequirements, TlsStart) {
    let host = relay.host.as_str();
    match relay.tls_mode.to_ascii_lowercase().as_str() {
        "none" => (TlsRequirements::disabled(host), TlsStart::AfterGreeting),
        "implicit" => (TlsRequirements::verified(host), TlsStart::Immediately),
        "verify" => (TlsRequirements::verified(host), TlsStart::AfterGreeting),
        "required" => (TlsRequirements::encrypted(host), TlsStart::AfterGreeting),
        _ => (TlsRequirements::opportunistic(host), TlsStart::AfterGreeting),
    }
}
