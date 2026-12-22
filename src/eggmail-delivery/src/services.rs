use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{Clock, Jitter, LogLevel, MessageTracer, MtaLog, SecretProtector};
use eggmail_dns::MxResolver;
use eggmail_dsn::BounceTokens;
use eggmail_policy::{DestinationThrottle, RetrySchedule, RoutePlanner, SendingLimits};
use eggmail_smtp_client::ConnectionPool;
use eggmail_storage::Storage;
use eggmail_tls::OutboundTlsPolicies;
use eggmail_tls::reporting::TlsReportCollector;
use time::OffsetDateTime;

use crate::dkim_signers::DkimSigners;
use crate::tls_policy_table::TlsPolicyTable;

const LOG_SOURCE: &str = "delivery";
const UNREADABLE_SECRET_HOLD: Duration = Duration::from_secs(5 * 60);
const UNREADABLE_SECRET_HOLD_JITTER: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct DeliveryServices {
    pub storage: Arc<Storage>,
    pub clock: Arc<dyn Clock>,
    pub mx: Arc<MxResolver>,
    pub tls: Arc<OutboundTlsPolicies>,
    pub tls_policies: Arc<TlsPolicyTable>,
    pub pool: Arc<ConnectionPool>,
    pub routes: Arc<RoutePlanner>,
    pub throttle: Arc<DestinationThrottle>,
    pub limits: Arc<SendingLimits>,
    pub retry: Arc<RetrySchedule>,
    pub dkim: Arc<DkimSigners>,
    pub secrets: Arc<dyn SecretProtector>,
    pub bounce_tokens: Option<BounceTokens>,
    pub tls_reports: Option<Arc<TlsReportCollector>>,
    pub log: Arc<dyn MtaLog>,
    pub tracer: MessageTracer,
    pub jitter: Jitter,
}

impl DeliveryServices {
    pub(crate) fn next_try_after_unreadable_secret(&self) -> OffsetDateTime {
        self.clock.now() + UNREADABLE_SECRET_HOLD + self.jitter.up_to(UNREADABLE_SECRET_HOLD_JITTER)
    }

    pub(crate) fn debug(&self, line: impl FnOnce() -> String) {
        if self.log.is_enabled(LogLevel::Debug) {
            self.log.write(LogLevel::Debug, LOG_SOURCE, &line(), None);
        }
    }

    pub(crate) fn log(&self, level: LogLevel, message: &str, error: Option<&(dyn Error + 'static)>) {
        self.log.write(level, LOG_SOURCE, message, error);
    }
}
