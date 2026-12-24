use std::sync::Arc;
use std::time::Duration;

use eggmail_core::Jitter;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_delivery::{DeliveryEngine, DeliveryOptions, DeliveryServices, DkimSigners, TlsPolicyTable};
use eggmail_dns::{MxResolver, MxResolverOptions};
use eggmail_dsn::BounceTokens;
use eggmail_policy::{
    DestinationThrottle, ReplicaCoordinator, ReplicaCoordinatorOptions, RetryOptions, RetrySchedule, RouteHealth,
    RouteHealthOptions, RoutePlanner, SendingCounterSync, SendingLimits, ThrottleLimits, ThrottleOptions,
};
use eggmail_smtp_client::{ClientOptions, ConnectionPool, PoolLimits};
use eggmail_storage::stores::config::ConfigStore;
use eggmail_tls::mta_sts::MtaStsOptions;
use eggmail_tls::reporting::{HttpsReportSender, ReportLimits, TlsReportCollector};
use eggmail_tls::{DaneLookups, MtaStsFetcher, MtaStsPolicies, OutboundTlsPolicies, TlsPreferences, TrustStore};

use super::RuntimeParts;
use crate::error::{Result, ServerError};
use crate::sending_limits;
use crate::settings::Settings;
use crate::settings::delivery::ThrottleSettings;
use crate::tls_reports::{TlsReportJournal, TlsReportSender, TlsReportServices};

const LONGEST_RETRY_DELAY: Duration = Duration::from_hours(8);
const SHORTEST_CONFIGURED_HINT: Duration = Duration::from_millis(1);
const LOG_SOURCE: &str = "state";

pub struct TlsReporting {
    pub journal: Arc<TlsReportJournal>,
    pub sender: TlsReportSender,
}

pub struct Outbound {
    pub delivery: Arc<DeliveryEngine>,
    pub pool: Arc<ConnectionPool>,
    pub limits: Arc<SendingLimits>,
    pub throttle: Arc<DestinationThrottle>,
    pub health: Arc<RouteHealth>,
    pub replicas: Option<ReplicaCoordinator>,
    pub tls_reporting: Option<TlsReporting>,
    counters: SendingCounterSync,
    config: ConfigStore,
    log: Arc<dyn MtaLog>,
}

impl Outbound {
    pub(super) async fn build(parts: &RuntimeParts, bounce_tokens: BounceTokens) -> Result<Self> {
        let RuntimeParts { storage, clock, log, secrets, network, .. } = parts;
        let settings = parts.settings();
        let delivery = &settings.delivery;
        let collector = settings
            .tls
            .reports_enabled
            .then(|| Arc::new(TlsReportCollector::new(Arc::clone(clock), ReportLimits::default())));
        let limits = SendingLimits::new(Arc::clone(clock), sending_limits::options_of(&settings.sending));
        let counters = SendingCounterSync::new(Arc::clone(&limits), Arc::clone(clock));
        counters.load(&storage.config).await?;
        let throttle = DestinationThrottle::new(Arc::clone(clock), throttle_options(&delivery.throttle));
        let throttle = throttle.map_err(ServerError::of)?;
        let health = RouteHealth::new(Arc::clone(clock), RouteHealthOptions::default()).map_err(ServerError::of)?;
        let pool = connection_pool(parts);
        let options = delivery_options(parts);
        let replicas = parts.replica_exchange().map(|exchange| {
            ReplicaCoordinator::new(
                exchange,
                options.owner.clone(),
                Arc::clone(clock),
                Arc::clone(&throttle),
                Arc::clone(&health),
                ReplicaCoordinatorOptions::default(),
                Arc::clone(log),
            )
        });
        let mx_options = MxResolverOptions {
            exclude_special_addresses: !delivery.allows_private_mx_addresses,
            ..MxResolverOptions::default()
        };
        let mx = MxResolver::new(Arc::clone(&network.dns), mx_options).map_err(ServerError::of)?;
        let retry = RetrySchedule::new(retry_options(&delivery.retry_delays), Jitter::default());
        let dkim = DkimSigners::new(
            storage.config.clone(),
            Arc::clone(secrets),
            Arc::clone(clock),
            DkimSigners::DEFAULT_REMEMBERED_FOR,
        );
        let services = DeliveryServices {
            storage: Arc::clone(storage),
            clock: Arc::clone(clock),
            mx: Arc::new(mx),
            tls: Arc::new(tls_policies(parts)),
            tls_policies: Arc::new(TlsPolicyTable::new(TlsPreferences::default())),
            pool: Arc::clone(&pool),
            routes: Arc::new(RoutePlanner::new(Arc::clone(&health))),
            throttle: Arc::clone(&throttle),
            limits: Arc::clone(&limits),
            retry: Arc::new(retry.map_err(ServerError::of)?),
            dkim: Arc::new(dkim),
            secrets: Arc::clone(secrets),
            bounce_tokens: Some(bounce_tokens),
            tls_reports: collector.clone(),
            log: Arc::clone(log),
            tracer: parts.tracer.clone(),
            jitter: Jitter::default(),
        };
        Ok(Self {
            delivery: DeliveryEngine::new(services, options).map_err(ServerError::of)?,
            pool,
            limits,
            throttle,
            health,
            replicas: replicas.transpose().map_err(ServerError::of)?,
            tls_reporting: collector.map(|collector| tls_reporting(parts, collector)),
            counters,
            config: storage.config.clone(),
            log: Arc::clone(log),
        })
    }

    pub async fn save_sending_counters(&self) {
        if let Err(error) = self.counters.flush(&self.config).await {
            let message = "could not persist the sending counters; they stay in memory for the next flush";
            self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }

    pub async fn save_tls_report_counters(&self) {
        let Some(TlsReporting { journal, .. }) = &self.tls_reporting else {
            return;
        };
        if let Err(error) = journal.flush().await {
            let message = "could not persist the TLS-RPT counters; they stay in memory for the next flush";
            self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }

    pub async fn save_state(&self) {
        self.save_sending_counters().await;
        self.save_tls_report_counters().await;
    }
}

fn delivery_options(parts: &RuntimeParts) -> DeliveryOptions {
    let settings = parts.settings();
    let delivery = &settings.delivery;
    DeliveryOptions {
        max_concurrent_groups: delivery.workers,
        max_tenant_share_percent: delivery.max_tenant_share,
        claim_batch_size: delivery.claim_batch_size,
        lease: delivery.claim_lease,
        idle_poll: delivery.poll_interval,
        max_recipients_per_transaction: delivery.max_recipients_per_transaction,
        bounce_domain: delivery.bounce_domain.clone(),
        remote_port: parts.network.remote_port.clone(),
        public_sending_address: delivery.public_sending_address,
        ..DeliveryOptions::new(&settings.host_name)
    }
}

fn connection_pool(parts: &RuntimeParts) -> Arc<ConnectionPool> {
    let settings = parts.settings();
    let options = ClientOptions {
        host_name: settings.greeting_name().to_owned(),
        prefers_chunking: settings.delivery.prefers_chunking,
        ..ClientOptions::default()
    };
    let limits = PoolLimits {
        max_idle_per_target: settings.delivery.max_idle_connections_per_target,
        max_messages_per_connection: settings.delivery.throttle.max_messages_per_connection,
        ..PoolLimits::default()
    };
    let trust = TrustStore::new((*parts.network.trusted_roots).clone());
    ConnectionPool::start(options, limits, trust, Arc::clone(&parts.clock))
}

fn tls_policies(parts: &RuntimeParts) -> OutboundTlsPolicies {
    let (network, clock) = (&parts.network, Arc::clone(&parts.clock));
    let fetcher = MtaStsFetcher::new(Arc::clone(&network.https));
    let mta_sts = MtaStsPolicies::new(Arc::clone(&network.dns), fetcher, clock, MtaStsOptions::default());
    OutboundTlsPolicies::new(Some(Arc::new(mta_sts)), Some(DaneLookups::new(Arc::clone(&network.dns))))
}

fn tls_reporting(parts: &RuntimeParts, collector: Arc<TlsReportCollector>) -> TlsReporting {
    let RuntimeParts { storage, clock, log, network, .. } = parts;
    let Settings { host_name, tls, .. } = parts.settings();
    let journal = TlsReportJournal::new(collector, storage.config.clone(), Arc::clone(clock), Arc::clone(log));
    let journal = Arc::new(journal);
    let services = TlsReportServices {
        storage: Arc::clone(storage),
        dns: Arc::clone(&network.dns),
        https: HttpsReportSender::new(Arc::clone(&network.https)),
        clock: Arc::clone(clock),
        log: Arc::clone(log),
    };
    let contact = tls.report_contact.clone().unwrap_or_else(|| format!("postmaster@{host_name}"));
    TlsReporting { sender: TlsReportSender::new(Arc::clone(&journal), services, host_name, &contact), journal }
}

fn throttle_options(settings: &ThrottleSettings) -> ThrottleOptions {
    ThrottleOptions {
        ceiling: ThrottleLimits {
            connections: settings.max_connections,
            messages_per_minute: settings.max_messages_per_minute,
        },
        initial: ThrottleLimits {
            connections: settings.initial_connections,
            messages_per_minute: settings.initial_messages_per_minute,
        },
        ..ThrottleOptions::default()
    }
}

pub fn retry_options(delays: &[Duration]) -> RetryOptions {
    let (Some(first), Some(last)) = (delays.first().copied(), delays.last().copied()) else {
        return RetryOptions::default();
    };
    RetryOptions {
        delays: delays.to_vec(),
        repeat_interval: last,
        final_attempt_margin: Duration::ZERO,
        first_connection_retry_delay: first,
        greylist_min_delay: first,
        greylist_max_delay: last,
        throttle_min_delay: first,
        min_hint: SHORTEST_CONFIGURED_HINT,
        max_hint: last,
        max_delay: last.max(LONGEST_RETRY_DELAY),
        ..RetryOptions::default()
    }
}
