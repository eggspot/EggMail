use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;

use eggmail_core::network_addresses::is_publicly_routable;
use eggmail_smtp_client::{ClientErrorKind, TlsSession};
use eggmail_tls::reporting::{FailedSession, TlsReportCollector};
use eggmail_tls::{PolicyType, TlsDecision, TlsFailure};

use crate::options::DeliveryOptions;

#[cfg(test)]
mod tests;

const UNUSED_PORT: u16 = 9;

pub(crate) struct TlsReports {
    collector: Option<Arc<TlsReportCollector>>,
    public_sending_address: Option<IpAddr>,
    reports_non_public_address: bool,
}

impl TlsReports {
    pub(crate) fn new(collector: Option<Arc<TlsReportCollector>>, options: &DeliveryOptions) -> Self {
        Self {
            collector,
            public_sending_address: options.public_sending_address,
            reports_non_public_address: options.reports_non_public_sending_address,
        }
    }

    pub(crate) fn record_blocked(&self, decision: &TlsDecision, destination: Option<IpAddr>) {
        let Some((collector, blocked)) = self.collector_for(decision).zip(decision.blocked.as_ref()) else {
            return;
        };
        let failed = FailedSession {
            failure: blocked.failure,
            mx_host: decision.mx_host.clone(),
            sending_address: self.reportable(destination.and_then(source_address_towards)),
            receiving_address: None,
            information: Some(blocked.reason.to_owned()),
        };
        collector.record_failure(&decision.recipient_domain, &decision.reported_policy, failed);
    }

    pub(crate) fn record_session(
        &self,
        decision: &TlsDecision,
        receiving_address: IpAddr,
        sending_address: Option<IpAddr>,
        session: Result<&TlsSession, &ClientErrorKind>,
    ) {
        let Some(collector) = self.collector_for(decision) else {
            return;
        };
        let failure = match session {
            Ok(session) => failure_of_session(decision, session),
            Err(error) => Some(failure_of_setup(error)),
        };
        let (domain, policy) = (&decision.recipient_domain, &decision.reported_policy);
        match failure {
            None => collector.record_success(domain, policy),
            Some(failure) => {
                let failed = FailedSession {
                    failure,
                    mx_host: decision.mx_host.clone(),
                    sending_address: self.reportable(sending_address),
                    receiving_address: Some(receiving_address),
                    information: None,
                };
                collector.record_failure(domain, policy, failed);
            }
        }
    }

    fn collector_for(&self, decision: &TlsDecision) -> Option<&TlsReportCollector> {
        let has_policy = decision.reported_policy.policy_type != PolicyType::NoPolicyFound;
        self.collector.as_deref().filter(|_| has_policy)
    }

    fn reportable(&self, local: Option<IpAddr>) -> Option<IpAddr> {
        let may_report = |address: &IpAddr| self.reports_non_public_address || is_publicly_routable(*address);
        self.public_sending_address.or(local.filter(may_report))
    }
}

fn failure_of_setup(error: &ClientErrorKind) -> TlsFailure {
    match error {
        ClientErrorKind::StartTlsNotOffered | ClientErrorKind::StartTlsRefused(_) => TlsFailure::StarttlsNotSupported,
        ClientErrorKind::HandshakeFailed { peer: Some(peer), .. } => {
            peer.failure.unwrap_or(TlsFailure::ValidationFailure)
        }
        _ => TlsFailure::ValidationFailure,
    }
}

fn failure_of_session(decision: &TlsDecision, session: &TlsSession) -> Option<TlsFailure> {
    let failure_of_peer = session.peer.as_ref().and_then(|peer| match (peer.is_accepted, peer.is_verified) {
        (false, _) => Some(peer.failure.unwrap_or(TlsFailure::ValidationFailure)),
        (true, false) => peer.failure,
        (true, true) => None,
    });
    let not_encrypted = (!session.is_encrypted()).then_some(TlsFailure::StarttlsNotSupported);
    failure_of_peer.or(decision.tolerated_failure).or(not_encrypted)
}

fn source_address_towards(destination: IpAddr) -> Option<IpAddr> {
    let any_address = match destination {
        IpAddr::V4(_) => IpAddr::from(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(_) => IpAddr::from(Ipv6Addr::UNSPECIFIED),
    };
    let socket = UdpSocket::bind(SocketAddr::new(any_address, 0)).ok()?;
    socket.connect(SocketAddr::new(destination, UNUSED_PORT)).ok()?;
    socket.local_addr().ok().map(|address| address.ip())
}
