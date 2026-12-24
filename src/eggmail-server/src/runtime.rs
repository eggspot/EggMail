pub mod intake;
pub mod metrics;
pub mod outbound;
pub mod services;

use std::sync::Arc;

use eggmail_auth::arc::{ArcValidator, ArcValidatorOptions};
use eggmail_core::message_trace::MessageTracer;
use eggmail_core::{Clock, Jitter, MtaLog, SecretProtector};
use eggmail_delivery::QueueSampler;
use eggmail_dsn::{BounceTokens, ForwardHopMarker, KeyRing, SenderRewriter};
use eggmail_http_client::Reach;
use eggmail_observability::{HealthCheck, MetricCatalog};
use eggmail_policy::{ReplicaExchange, VerificationOptions, VerificationSchedule};
use eggmail_smtp_server::MailGate;
use eggmail_storage::stores::config::ConfigStore;
use eggmail_storage::{Storage, StorageEnvironment};
use eggmail_storage_portability::SwitchEndpoint;
use eggmail_webhooks::{PlatformEndpoint, WebhookDispatcher, WebhookDispatcherParts, WebhookSender};

use self::intake::{Intake, IntakeServices};
use self::metrics::MetricSources;
use self::outbound::Outbound;
use crate::api::agents::oauth::clients::ClientDocuments;
use crate::api::mail::events::BETWEEN_CHECKS;
use crate::api::unsubscribe::UnsubscribeLinks;
use crate::api::{Api, ApiServices};
use crate::audit::AuditLog;
use crate::backup::ScheduledBackups;
use crate::company_upkeep::{CompanyUpkeep, Holds};
use crate::change_signal::ChangeSignal;
use crate::domains::checker::DomainChecker;
use crate::domains::records::RecordOptions;
use crate::domains::registration::DomainRegistrar;
use crate::domains::verification::DomainVerification;
use crate::dmarc_reports::DmarcObserver;
use crate::dmarc_reports::sender::{DmarcReportSender, DmarcReportServices};
use crate::error::{Result, ServerError};
use crate::gateway::{Gateway, GatewayServices};
use crate::gateway_connections::{GatewayConnectionServices, GatewayConnections};
use crate::health::{CertificateCheck, HealthMonitor, StorageCheck};
use crate::imap::MailAccessServices;
use crate::imports::connector::Connector;
use crate::imports::{ImportNetwork, ImportServices, Imports};
use crate::inbound::InboundReceiveOptions;
use crate::inbound::actions::arc_sealers::ArcSealers;
use crate::inbound::actions::forwarder::MAX_ARC_INSTANCES;
use crate::inbound::actions::{
    ActionRunner, ActionRunnerOptions, ActionServices, Forwarder, ForwarderOptions, ForwarderServices, WebhookAction,
    WebhookActionOptions, WebhookActionServices,
};
use crate::ingest::Wake;
use crate::mail_clock::MailClock;
use crate::mailboxes::automatic_replies::AutomaticReplies;
use crate::mailboxes::delivery::{MailboxDelivery, MailboxDeliveryServices};
use crate::mailboxes::mail_writer::MailWriter;
use crate::mailboxes::purge::MailboxPurge;
use crate::mailboxes::quotas::MailboxQuotas;
use crate::mailboxes::sending::{MailboxSender, MailboxSenderServices};
use crate::mailboxes::sent_mail::SentMailUpdates;
use crate::mailboxes::spam_lessons::SpamLessons;
use crate::mailboxes::watch::MailWatch;
use crate::maintenance::Maintenance;
use crate::network::Network;
use crate::object_storage::health::ObjectStorageCheck;
use crate::object_storage::upkeep::ObjectUpkeep;
use crate::object_storage::{ObjectStorage, ObjectStorageServices};
use crate::oidc::OidcClient;
use crate::oidc::companies::{CompanyProviderServices, CompanyProviders};
use crate::personal_collections::PersonalCollections;
use crate::platform_events::PlatformEvents;
use crate::protection::Protection;
use crate::protection::virus_scan::VirusScanner;
use crate::secrets::bounce_keys::{self, BounceKeyRotation};
use crate::security::app_passwords::AppPasswords;
use crate::sending_limits::SendingLimitRefresh;
use crate::settings::{LoadedSettings, Settings};
use crate::spam_filter::SpamFilter;
use crate::startup::advice;
use crate::startup::gate::StartMode;
use crate::stored_bodies::StoredBodies;
use crate::switching::backend_switch::{BackendSwitch, BackendSwitchServices};
use crate::switching::control::{SwitchControl, SwitchWatcher};
use crate::switching::store::are_keys_protected;
use crate::tls::acme::authority::{AuthorityTiming, CertificateAuthority};
use crate::tls::acme::challenge_listener::{ChallengeListener, ChallengeListenerOptions};
use crate::tls::acme::cloudflare::CloudflareRecords;
use crate::tls::acme::http_challenges::HttpChallenges;
use crate::tls::acme::renewal::{CertificateRenewal, CertificateRenewalParts};
use crate::tls::certificate_orders::CertificateOrders;
use crate::tls::material::CertificateFiles;
use crate::tls::served_certificates::{CertificateOptions, ServedCertificates};
use crate::usage::UsageCounter;
use crate::web_push::keys::PushKeys;
use crate::web_push::{WebPush, WebPushServices};
use crate::webhook_networks::WebhookNetworks;

#[derive(Clone)]
pub struct RuntimeParts {
    pub settings: Arc<LoadedSettings>,
    pub storage: Arc<Storage>,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub tracer: MessageTracer,
    pub secrets: Arc<dyn SecretProtector>,
    pub network: Network,
    pub start_mode: StartMode,
}

impl RuntimeParts {
    pub fn settings(&self) -> &Settings {
        &self.settings.settings
    }

    fn config(&self) -> ConfigStore {
        self.storage.config.clone()
    }

    fn replica_exchange(&self) -> Option<Arc<dyn ReplicaExchange>> {
        self.storage.coordination.clone().map(|coordination| Arc::new(coordination) as _)
    }
}

#[derive(Default)]
struct Changes {
    domains: Arc<ChangeSignal>,
    content_settings: Arc<ChangeSignal>,
    inbound: Arc<ChangeSignal>,
    company: Arc<ChangeSignal>,
}

struct Wakes {
    delivery: Wake,
    inbound_actions: Wake,
}

#[derive(Clone)]
struct AddressSigning {
    tokens: BounceTokens,
    rewriter: SenderRewriter,
    hop_marker: ForwardHopMarker,
}

impl AddressSigning {
    fn new(ring: &Arc<KeyRing>, srs_max_age_days: u32) -> Result<Self> {
        let max_age_days = u16::try_from(srs_max_age_days).unwrap_or(u16::MAX);
        Ok(Self {
            tokens: BounceTokens::new(Arc::clone(ring)),
            rewriter: SenderRewriter::new(Arc::clone(ring), max_age_days).map_err(ServerError::of)?,
            hop_marker: ForwardHopMarker::new(Arc::clone(ring)),
        })
    }
}

pub struct Acme {
    pub renewal: Arc<CertificateRenewal>,
    pub listener: Option<Arc<ChallengeListener>>,
}

pub struct Runtime {
    pub parts: RuntimeParts,
    pub mail_gate: MailGate,
    pub certificates: Arc<ServedCertificates>,
    pub acme: Option<Acme>,
    pub bounce_keys: Arc<BounceKeyRotation>,
    pub outbound: Arc<Outbound>,
    pub sending_limits: SendingLimitRefresh,
    pub webhooks: Arc<WebhookDispatcher>,
    pub inbound_actions: Arc<ActionRunner>,
    pub intake: Intake,
    pub verification: Arc<DomainVerification>,
    pub maintenance: Arc<Maintenance>,
    pub mailbox_purge: MailboxPurge,
    pub usage_counter: UsageCounter,
    pub company_upkeep: CompanyUpkeep,
    pub dmarc_reports: Option<DmarcReportSender>,
    pub mailbox_sender: Arc<MailboxSender>,
    pub sent_mail: SentMailUpdates,
    pub mail_watch: Arc<MailWatch>,
    pub mail_access: MailAccessServices,
    pub imports: Arc<Imports>,
    pub gateway: Arc<Gateway>,
    pub gateway_connections: GatewayConnections,
    pub backups: Option<Arc<ScheduledBackups>>,
    pub object_upkeep: Option<Arc<ObjectUpkeep>>,
    pub queue_sampler: Arc<QueueSampler>,
    pub metrics: Arc<MetricCatalog>,
    pub api: Arc<Api>,
    pub switch_control: Arc<SwitchControl>,
    pub switch_watcher: SwitchWatcher,
    pub backend_switch: Arc<BackendSwitch>,
    pub push: Arc<WebPush>,
    pub mail_clock: MailClock,
}

impl Runtime {
    pub async fn build(parts: RuntimeParts) -> Result<Self> {
        let RuntimeParts { storage, clock, log, secrets, network, .. } = &parts;
        let settings = parts.settings();
        let changes = Changes::default();
        let objects = object_storage(&parts).await?;
        let bodies = StoredBodies::new(objects.clone());
        let mail_gate = MailGate::default();
        let certificates = served_certificates(&parts).await?;
        let acme = settings.acme.enabled.then(|| acme(&parts)).transpose()?;
        let ring = Arc::new(bounce_keys::load_or_create(&storage.config, &**secrets, &**clock).await?);
        let signing = AddressSigning::new(&ring, settings.inbound.srs_max_age_days)?;
        let outbound = Arc::new(Outbound::build(&parts, signing.tokens.clone()).await?);
        let webhook_networks = Arc::new(WebhookNetworks::new(parts.config(), Arc::clone(clock)));
        let webhook_sender = Arc::new(WebhookSender::new(
            network.http.clone(),
            Arc::clone(&webhook_networks) as _,
            Arc::clone(clock),
            settings.webhooks.sender.clone(),
        ));
        let receive_options = Arc::new(receive_options(settings));
        let delivery = Arc::clone(&outbound.delivery);
        let wake_delivery: Wake = Arc::new(move || delivery.wake());
        let forwarder = forwarder(&parts, &signing, &receive_options, Arc::clone(&wake_delivery));
        let inbound_actions = action_runner(&parts, bodies.clone(), Arc::clone(&webhook_sender), forwarder);
        let runner = Arc::clone(&inbound_actions);
        let wakes = Wakes { delivery: wake_delivery, inbound_actions: Arc::new(move || runner.wake()) };
        let platform = settings.platform.events_endpoint().map_err(ServerError::new)?;
        let platform_events = PlatformEvents::new(storage, Arc::clone(clock), Arc::clone(log), platform.is_some());
        let mail_writer = MailWriter::new(storage.mail.clone(), objects.clone());
        let default_quota_bytes = settings.mail.default_quota_bytes;
        let quotas =
            MailboxQuotas::new(Arc::clone(storage), platform_events.clone(), Arc::clone(log), default_quota_bytes);
        let scanner = VirusScanner::of_settings(&settings.virus_scan, Arc::clone(clock), Arc::clone(log));
        let protection = Arc::new(Protection::new(
            parts.config(),
            scanner.map(Arc::new),
            Arc::clone(&changes.company),
            Arc::clone(clock),
            Arc::clone(log),
        ));
        let push = Arc::new(WebPush::new(WebPushServices {
            storage: Arc::clone(storage),
            keys: PushKeys::load_or_create(&storage.config, &**secrets, &**clock, &settings.host_name).await?,
            http: network.http.clone(),
            reach: Reach::public(),
            clock: Arc::clone(clock),
            log: Arc::clone(log),
        }));
        let collections = PersonalCollections::new(Arc::clone(storage), Arc::clone(clock));
        let mailbox_delivery = MailboxDelivery::new(MailboxDeliveryServices {
            storage: Arc::clone(storage),
            writer: mail_writer.clone(),
            platform: platform_events.clone(),
            log: Arc::clone(log),
            quotas: quotas.clone(),
            protection: Arc::clone(&protection),
            replies: AutomaticReplies::new(Arc::clone(storage), Arc::clone(clock), Arc::clone(&wakes.delivery)),
            wake_actions: Arc::clone(&wakes.inbound_actions),
            push: Arc::clone(&push),
            collections: collections.clone(),
            clock: Arc::clone(clock),
        });
        let http = network.http.clone();
        let host_name = settings.host_name.as_str();
        let spam_filter =
            SpamFilter::of_settings(&settings.spam_filter, host_name, http, Arc::clone(clock), Arc::clone(log))?;
        let spam_filter = spam_filter.map(Arc::new);
        let gateway_services = GatewayServices {
            storage: Arc::clone(storage),
            secrets: Arc::clone(secrets),
            bodies: bodies.clone(),
            mail_gate: mail_gate.clone(),
            clock: Arc::clone(clock),
            log: Arc::clone(log),
            wake_delivery: Arc::clone(&wakes.delivery),
            host_name: host_name.to_owned(),
        };
        let gateway = Arc::new(Gateway::new(gateway_services, settings.gateway.clone()));
        let sends_dmarc_reports = settings.inbound.enabled && settings.inbound.sends_dmarc_reports;
        let dmarc_observer = sends_dmarc_reports.then(Arc::<DmarcObserver>::default);
        let dmarc_reports = dmarc_observer.as_ref().map(|observer| {
            DmarcReportSender::new(DmarcReportServices {
                storage: Arc::clone(storage),
                observer: Arc::clone(observer),
                dns: Arc::clone(&network.dns),
                clock: Arc::clone(clock),
                log: Arc::clone(log),
                wake_delivery: Arc::clone(&wakes.delivery),
                host_name: host_name.to_owned(),
            })
        });
        let intake_services = IntakeServices {
            signing: &signing,
            receive_options,
            changes: &changes,
            wakes: &wakes,
            mailboxes: mailbox_delivery.clone(),
            gateway: Arc::clone(&gateway),
            spam_filter: spam_filter.clone(),
            dmarc_observer: dmarc_observer.clone(),
        };
        let intake = Intake::build(&parts, intake_services).await?;
        let mailbox_sender = Arc::new(MailboxSender::new(MailboxSenderServices {
            storage: Arc::clone(storage),
            writer: mail_writer.clone(),
            submitter: Arc::clone(&intake.submitter),
            protection,
            quotas: quotas.clone(),
            clock: Arc::clone(clock),
            log: Arc::clone(log),
            daily_send_limit: settings.mail.daily_send_limit,
            wake_delivery: Arc::clone(&wakes.delivery),
        }));
        let mail_watch = Arc::new(MailWatch::new(storage.mail.clone(), Arc::clone(log)));
        let spam_lessons = SpamLessons::new(spam_filter, storage.mail.clone(), bodies.clone());
        let mail_access = MailAccessServices {
            storage: Arc::clone(storage),
            app_passwords: AppPasswords::new(parts.config(), Arc::clone(clock)),
            throttle: Arc::clone(&intake.throttle),
            writer: mail_writer.clone(),
            bodies: bodies.clone(),
            watch: Arc::clone(&mail_watch),
            spam_lessons: spam_lessons.clone(),
            quotas: quotas.clone(),
            mail_gate: mail_gate.clone(),
            clock: Arc::clone(clock),
            log: Arc::clone(log),
        };
        let import_network = ImportNetwork {
            http: network.http.clone(),
            trusted_roots: Arc::clone(&network.trusted_roots),
            microsoft: network.microsoft.clone(),
        };
        let imports = Arc::new(Imports::new(ImportServices {
            storage: Arc::clone(storage),
            writer: mail_writer.clone(),
            connector: Connector::of_settings(settings, import_network)?,
            secrets: Arc::clone(secrets),
            mail_gate: mail_gate.clone(),
            clock: Arc::clone(clock),
            log: Arc::clone(log),
            max_message_bytes: settings.smtp.max_message_size,
            quotas: quotas.clone(),
            max_concurrent: settings.import.max_concurrent,
        }));
        let gateway_connections = GatewayConnections::new(GatewayConnectionServices {
            storage: Arc::clone(storage),
            secrets: Arc::clone(secrets),
            mailboxes: mailbox_delivery.clone(),
            http: network.http.clone(),
            mail_gate: mail_gate.clone(),
            clock: Arc::clone(clock),
            log: Arc::clone(log),
            max_message_bytes: settings.smtp.max_message_size,
        });
        let sent_mail = SentMailUpdates::new(
            Arc::clone(storage),
            bodies.clone(),
            mailbox_delivery.clone(),
            Arc::clone(clock),
            Arc::clone(log),
            host_name,
        );
        let backups =
            ScheduledBackups::of_settings(&settings.backup, Arc::clone(storage), Arc::clone(clock), Arc::clone(log));
        let backups = backups.map(Arc::new);
        let queue_sampler = Arc::new(QueueSampler::new(Arc::clone(storage), Arc::clone(clock), Arc::clone(log)));
        let metrics = Arc::new(metrics::catalog(MetricSources {
            storage,
            certificates: &certificates,
            queue_sampler: &queue_sampler,
            inbound_actions: &inbound_actions,
            inbound: intake.inbound.as_ref(),
            backups: backups.as_ref(),
            objects: objects.as_ref(),
        }));
        let switch_control = Arc::new(SwitchControl::new(
            parts.start_mode,
            mail_gate.clone(),
            Arc::clone(&outbound),
            Arc::clone(&inbound_actions),
            Arc::clone(log),
        ));
        let endpoint = SwitchEndpoint {
            storage: Arc::clone(storage),
            secrets: Arc::clone(secrets),
            keys_protected_at_rest: are_keys_protected(&settings.secrets, storage).await?,
        };
        let switch_watcher = SwitchWatcher::new(
            endpoint.clone(),
            Arc::clone(&switch_control),
            Arc::clone(clock),
            Arc::clone(log),
            settings.switch.quiesce_timeout,
        );
        let backend_switch = Arc::new(BackendSwitch::new(BackendSwitchServices {
            source: endpoint,
            settings: Arc::clone(&parts.settings),
            bootstrap_file: parts.settings.layers.bootstrap_file().to_path_buf(),
            host: Arc::clone(&switch_control) as _,
            environment: StorageEnvironment {
                clock: Arc::clone(clock),
                log: Arc::clone(log),
                trusted_roots: Arc::clone(&network.trusted_roots),
            },
        }));
        let verification = domain_verification(&parts, Arc::clone(&changes.domains), platform_events.clone())?;
        let verification = Arc::new(verification);
        let maintenance = Arc::new(Maintenance::new(Arc::clone(storage), Arc::clone(clock), Arc::clone(log)));
        let mailbox_purge = MailboxPurge::new(Arc::clone(storage), Arc::clone(clock), Arc::clone(log));
        let company_upkeep = CompanyUpkeep::new(Arc::clone(storage), Arc::clone(clock), Arc::clone(log));
        let usage_counter =
            UsageCounter::new(Arc::clone(storage), mail_gate.clone(), Arc::clone(clock), Arc::clone(log));
        let bounce_keys = Arc::new(BounceKeyRotation::new(
            parts.config(),
            Arc::clone(secrets),
            ring,
            Arc::clone(clock),
            Arc::clone(log),
            settings.secrets.bounce_key_rotation_days,
            settings.inbound.srs_max_age_days,
        ));
        let sending_limits = SendingLimitRefresh {
            limits: Arc::clone(&outbound.limits),
            config: parts.config(),
            settings: settings.sending.clone(),
            log: Arc::clone(log),
        };
        let renewal = acme.as_ref().map(|acme| Arc::clone(&acme.renewal));
        let delivery = Arc::clone(&outbound.delivery);
        let oidc = OidcClient::of_settings(settings, network.http.clone(), Arc::clone(clock))?;
        let origin = settings.dashboard.public_origin();
        let unsubscribe_links =
            UnsubscribeLinks::load_or_create(&storage.config, &**secrets, &**clock, origin).await?;
        let api = Api::new(ApiServices {
            settings: Arc::clone(&parts.settings),
            storage: Arc::clone(storage),
            clock: Arc::clone(clock),
            log: Arc::clone(log),
            audit: AuditLog::new(parts.config(), Arc::clone(clock), Arc::clone(log)),
            holds: Holds::new(Arc::clone(storage)),
            secrets: Arc::clone(secrets),
            throttle: Arc::clone(&intake.throttle),
            submitter: Arc::clone(&intake.submitter),
            mailbox_sender: Arc::clone(&mailbox_sender),
            mail_writer,
            deliveries: mailbox_delivery,
            mail_watch: Arc::clone(&mail_watch),
            quotas,
            time_between_mail_checks: BETWEEN_CHECKS,
            spam_lessons,
            imports: Arc::clone(&imports),
            gateway: Arc::clone(&gateway),
            bodies,
            verification: Arc::clone(&verification),
            dns: Arc::clone(&network.dns),
            health: Arc::new(health_monitor(&parts, objects.clone())),
            metrics: settings.observability.metrics_endpoint_enabled.then(|| Arc::clone(&metrics)),
            maintenance: Arc::clone(&maintenance),
            bounce_keys: Arc::clone(&bounce_keys),
            certificates: Arc::clone(&certificates),
            certificate_orders: Arc::new(CertificateOrders::new(renewal, Arc::clone(log))),
            storage_switch: Arc::clone(&backend_switch) as _,
            webhook_networks: Arc::clone(&webhook_networks),
            oidc: oidc.map(Arc::new),
            http: network.http.clone(),
            collections: collections.clone(),
            unsubscribe_links,
            push: Arc::clone(&push),
            company_providers: CompanyProviders::new(CompanyProviderServices {
                config: parts.config(),
                secrets: Arc::clone(secrets),
                http: network.http.clone(),
                networks: Arc::clone(&webhook_networks),
                clock: Arc::clone(clock),
                origin: settings.dashboard.public_origin(),
            }),
            platform_events,
            client_documents: ClientDocuments::new(network.http.clone(), Reach::public()),
            mail_gate: mail_gate.clone(),
            inbound_changes: changes.inbound,
            company_changes: changes.company,
            content_setting_changes: changes.content_settings,
            wake_delivery: wakes.delivery,
            wake_inbound_actions: wakes.inbound_actions,
            refresh_routes: Arc::new(move || delivery.request_config_refresh()),
        });
        let mail_clock = MailClock::new(Arc::clone(&api));
        let webhooks = webhook_dispatcher(&parts, webhook_sender, platform);
        let object_upkeep = objects.map(|objects| {
            Arc::new(ObjectUpkeep::new(objects, Arc::clone(storage), Arc::clone(clock), Arc::clone(log)))
        });
        Ok(Self {
            mail_gate,
            certificates,
            acme,
            bounce_keys,
            outbound,
            sending_limits,
            webhooks,
            inbound_actions,
            intake,
            verification,
            maintenance,
            mailbox_purge,
            usage_counter,
            company_upkeep,
            dmarc_reports,
            mailbox_sender,
            sent_mail,
            mail_watch,
            mail_access,
            imports,
            gateway,
            gateway_connections,
            backups,
            object_upkeep,
            queue_sampler,
            metrics,
            api,
            switch_control,
            switch_watcher,
            backend_switch,
            push,
            mail_clock,
            parts,
        })
    }
}

async fn object_storage(parts: &RuntimeParts) -> Result<Option<Arc<ObjectStorage>>> {
    let services = ObjectStorageServices {
        http: parts.network.http.clone(),
        config: parts.config(),
        secrets: Arc::clone(&parts.secrets),
        clock: Arc::clone(&parts.clock),
        log: Arc::clone(&parts.log),
        data_directory: parts.storage.options().sqlite.data_directory.clone(),
    };
    Ok(ObjectStorage::open(&parts.settings().object_storage, services).await?.map(Arc::new))
}

async fn served_certificates(parts: &RuntimeParts) -> Result<Arc<ServedCertificates>> {
    let settings = parts.settings();
    let options = CertificateOptions {
        host_name: settings.host_name.clone(),
        follows_host_name: advice::has_chosen_host_name(&parts.settings.layers),
        files: CertificateFiles::of_settings(&settings.tls),
        poll_interval: settings.tls.poll_interval,
    };
    let RuntimeParts { clock, log, secrets, .. } = parts;
    let certificates =
        ServedCertificates::new(parts.config(), Arc::clone(secrets), Arc::clone(clock), Arc::clone(log), options);
    certificates.start().await?;
    Ok(Arc::new(certificates))
}

fn acme(parts: &RuntimeParts) -> Result<Acme> {
    let RuntimeParts { clock, log, secrets, network, .. } = parts;
    let settings = &parts.settings().acme;
    let authority_url = settings
        .authority_url()
        .ok_or_else(|| ServerError::new("Acme:Directory and Acme:DirectoryUrl name no certificate authority."))?;
    let authority = CertificateAuthority::new(
        network.http.clone(),
        authority_url,
        AuthorityTiming::default(),
        Arc::clone(clock),
        Arc::clone(log),
    );
    let dns = if settings.uses_dns() {
        CloudflareRecords::of_settings(settings, network.http.clone()).map_err(ServerError::of)?
    } else {
        None
    };
    let challenges =
        settings.uses_http().then(|| Arc::new(HttpChallenges::new(parts.config(), Arc::clone(clock), Arc::clone(log))));
    let listener = challenges.clone().map(|challenges| {
        let options = ChallengeListenerOptions::new(settings.http_address, settings.http_port);
        ChallengeListener::new(challenges, Arc::clone(log), options)
    });
    let renewal = CertificateRenewal::new(CertificateRenewalParts {
        config: parts.config(),
        secrets: Arc::clone(secrets),
        authority,
        dns,
        http: challenges,
        settings: settings.clone(),
        clock: Arc::clone(clock),
        log: Arc::clone(log),
        jitter: Jitter::default(),
    });
    Ok(Acme { renewal: Arc::new(renewal), listener })
}

fn receive_options(settings: &Settings) -> InboundReceiveOptions {
    let retention = &settings.storage.inbound;
    InboundReceiveOptions::of_settings(
        &settings.inbound,
        &settings.host_name,
        settings.smtp.max_message_size,
        i64::from(retention.retention_days),
        i64::from(retention.max_retention_days),
    )
}

fn forwarder(
    parts: &RuntimeParts,
    signing: &AddressSigning,
    receive_options: &InboundReceiveOptions,
    wake_delivery: Wake,
) -> Forwarder {
    let RuntimeParts { storage, clock, log, secrets, network, .. } = parts;
    let arc_options = ArcValidatorOptions { max_instances: MAX_ARC_INSTANCES, ..ArcValidatorOptions::default() };
    let services = ForwarderServices {
        storage: Arc::clone(storage),
        rewriter: signing.rewriter.clone(),
        hop_marker: signing.hop_marker.clone(),
        arc_validator: ArcValidator::new(Arc::clone(&network.dns), arc_options),
        arc_sealers: ArcSealers::new(parts.config(), Arc::clone(secrets), Arc::clone(clock)),
        clock: Arc::clone(clock),
        log: Arc::clone(log),
        wake_delivery,
    };
    let options = ForwarderOptions::of_settings(parts.settings(), &receive_options.authentication_results_id);
    Forwarder::new(services, options)
}

fn action_runner(
    parts: &RuntimeParts,
    bodies: StoredBodies,
    sender: Arc<WebhookSender>,
    forwarder: Forwarder,
) -> Arc<ActionRunner> {
    let RuntimeParts { storage, clock, log, secrets, .. } = parts;
    let settings = parts.settings();
    let webhook_services = WebhookActionServices {
        config: parts.config(),
        outbox: storage.webhooks.clone(),
        sender,
        secrets: Arc::clone(secrets),
        clock: Arc::clone(clock),
        log: Arc::clone(log),
    };
    let services = ActionServices {
        storage: Arc::clone(storage),
        bodies,
        webhook: WebhookAction::new(webhook_services, WebhookActionOptions::of_settings(settings)),
        forwarder: Arc::new(forwarder),
        clock: Arc::clone(clock),
        log: Arc::clone(log),
    };
    ActionRunner::new(services, ActionRunnerOptions::of_settings(settings))
}

fn webhook_dispatcher(
    parts: &RuntimeParts,
    sender: Arc<WebhookSender>,
    platform: Option<PlatformEndpoint>,
) -> Arc<WebhookDispatcher> {
    let dispatcher_parts = WebhookDispatcherParts {
        outbox: parts.storage.webhooks.clone(),
        config: parts.config(),
        platform,
        sender,
        secrets: Arc::clone(&parts.secrets),
        clock: Arc::clone(&parts.clock),
        log: Arc::clone(&parts.log),
        tracer: Arc::new(parts.tracer.clone()),
    };
    WebhookDispatcher::new(dispatcher_parts, parts.settings().webhooks.dispatcher.clone())
}

fn domain_verification(
    parts: &RuntimeParts,
    changes: Arc<ChangeSignal>,
    platform: PlatformEvents,
) -> Result<DomainVerification> {
    let schedule = VerificationSchedule::new(VerificationOptions::default()).map_err(ServerError::of)?;
    let registrar = DomainRegistrar {
        config: parts.config(),
        secrets: Arc::clone(&parts.secrets),
        clock: Arc::clone(&parts.clock),
        options: Arc::new(RecordOptions::of_settings(parts.settings())),
        schedule,
        changes,
    };
    let checker = DomainChecker::new(Arc::clone(&parts.network.dns), Arc::clone(&parts.clock));
    Ok(DomainVerification::new(registrar, checker, platform, Arc::clone(&parts.log)))
}

fn health_monitor(parts: &RuntimeParts, objects: Option<Arc<ObjectStorage>>) -> HealthMonitor {
    let certificates = CertificateCheck {
        config: parts.config(),
        clock: Arc::clone(&parts.clock),
        acme: parts.settings().acme.clone(),
    };
    let mut checks: Vec<Arc<dyn HealthCheck>> =
        vec![Arc::new(StorageCheck(Arc::clone(&parts.storage))), Arc::new(certificates)];
    checks.extend(objects.map(|objects| Arc::new(ObjectStorageCheck(objects)) as _));
    HealthMonitor::new(checks, Arc::clone(&parts.clock), Arc::clone(&parts.log))
}
