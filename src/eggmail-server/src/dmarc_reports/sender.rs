use std::sync::Arc;
use std::time::Duration;

use eggmail_auth::dmarc::{AlignmentMode, DmarcPolicy, ReportAuthorizer, ReportUri};
use eggmail_auth::reports::{
    AggregateReport, PublishedPolicy, ReportFile, ReportMetadata, ReportRecord, SpfReportResult,
};
use eggmail_auth::spf::{SpfIdentity, SpfStatus};
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::{EmailAddress, ids};
use eggmail_dns::DnsResolver;
use eggmail_mime::{Attachment, Mailbox, MessageBuilder, MessageBuilderOptions};
use eggmail_storage::Storage;
use eggmail_storage::instants::{day_number, day_start};
use eggmail_storage::records::{AcceptedMessage, AcceptedRecipient, DmarcObservation, MessageSource};
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;

use super::{DmarcObserver, LOG_SOURCE, PASS, StoredPolicy};
use crate::error::{Result, ServerError};
use crate::ingest::Wake;

const LEASE_NAME: &str = "dmarc-report-sender";
const LEASE: Duration = Duration::from_mins(10);
const BETWEEN_SAVES: Duration = Duration::from_mins(1);
const SAVES_BETWEEN_RUNS: u32 = 60;
const LIFETIME: Duration = Duration::from_hours(48);
const DAY: Duration = Duration::from_hours(24);
const GZIP: &str = "application/gzip";
const MOST_DESTINATIONS: usize = 5;

pub struct DmarcReportServices {
    pub storage: Arc<Storage>,
    pub observer: Arc<DmarcObserver>,
    pub dns: Arc<dyn DnsResolver>,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub wake_delivery: Wake,
    pub host_name: String,
}

pub struct DmarcReportSender {
    services: DmarcReportServices,
    authorizer: ReportAuthorizer,
    owner: String,
}

impl DmarcReportSender {
    pub fn new(services: DmarcReportServices) -> Self {
        let authorizer = ReportAuthorizer::new(Arc::clone(&services.dns));
        Self { services, authorizer, owner: format!("{LEASE_NAME}-{}", ids::compact(ids::new_id())) }
    }

    pub async fn run(&self) {
        let mut ticks = interval(BETWEEN_SAVES);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut saves = 0_u32;
        loop {
            ticks.tick().await;
            if let Err(error) = self.services.observer.save(&self.services.storage.config).await {
                self.log(LogLevel::Warning, "what was seen for DMARC reports could not be saved", Some(&error));
            }

            saves = saves.wrapping_add(1);
            if saves.is_multiple_of(SAVES_BETWEEN_RUNS)
                && let Err(error) = self.run_once().await
            {
                self.log(LogLevel::Error, "the DMARC reports of the day could not be sent; tried again", Some(&error));
            }
        }
    }

    pub async fn run_once(&self) -> Result<usize> {
        let config = &self.services.storage.config;
        let now = self.services.clock.now();
        if config.acquire_lease(LEASE_NAME, &self.owner, LEASE, now).await?.is_none() {
            return Ok(0);
        }

        let mut sent = 0;
        for (day, policy_domain) in config.dmarc_domains_to_report(day_number(now)).await? {
            if config.acquire_lease(LEASE_NAME, &self.owner, LEASE, self.services.clock.now()).await?.is_none() {
                return Ok(sent);
            }

            let observations = config.dmarc_observations(day, &policy_domain).await?;
            match self.report(day, &policy_domain, &observations).await {
                Ok(count) => sent += count,
                Err(error) => {
                    self.log(LogLevel::Warning, &format!("no DMARC report for {policy_domain}"), Some(&error));
                }
            }

            config.forget_dmarc_observations(day, &policy_domain).await?;
        }

        config.release_lease(LEASE_NAME, &self.owner).await?;
        if sent > 0 {
            (self.services.wake_delivery)();
            self.log(LogLevel::Information, &format!("sent {sent} DMARC report(s)"), None);
        }

        Ok(sent)
    }

    async fn report(&self, day: i64, domain: &str, observations: &[DmarcObservation]) -> Result<usize> {
        let policy: Option<StoredPolicy> =
            observations.last().and_then(|observation| serde_json::from_str(&observation.policy_json).ok());
        let Some(policy) = policy else {
            return Ok(0);
        };
        let uris: Vec<ReportUri> = policy.report_to.iter().filter_map(|uri| ReportUri::parse(uri)).collect();
        let destinations = self.authorizer.authorized_of(domain, &uris).await;
        let report = self.written(day, domain, &policy, observations);
        let mut sent = 0;
        for destination in destinations.iter().take(MOST_DESTINATIONS) {
            let Some(to) = &destination.mail_address else {
                continue;
            };
            for file in report.to_files(destination.max_size).map_err(ServerError::of)? {
                self.queue(to, domain, file).await?;
                sent += 1;
            }
        }

        Ok(sent)
    }

    fn written(
        &self,
        day: i64,
        domain: &str,
        policy: &StoredPolicy,
        observations: &[DmarcObservation],
    ) -> AggregateReport {
        let begin = day_start(day);
        let parsed = |name: &str| DmarcPolicy::parse(name).unwrap_or_default();
        let to_record = |observation: &DmarcObservation| {
            let is_spf_aligned = observation.spf == PASS;
            ReportRecord {
                source_ip: observation.source.clone(),
                count: u64::try_from(observation.message_count).unwrap_or_default(),
                header_from: observation.header_from.clone(),
                envelope_from: observation.envelope_from.clone(),
                envelope_to: None,
                disposition: parsed(&observation.disposition),
                is_dkim_aligned: observation.dkim == PASS,
                is_spf_aligned,
                override_reasons: Vec::new(),
                dkim_results: Vec::new(),
                spf_results: vec![SpfReportResult {
                    domain: observation.envelope_from.clone(),
                    identity: SpfIdentity::MailFrom,
                    status: if is_spf_aligned { SpfStatus::Pass } else { SpfStatus::Fail },
                }],
            }
        };
        AggregateReport {
            metadata: ReportMetadata {
                organization_name: self.services.host_name.clone(),
                contact_email: format!("postmaster@{}", self.services.host_name),
                extra_contact_info: None,
                report_id: format!("{}@{}", ids::compact(ids::new_id_at(begin)), self.services.host_name),
                begin,
                end: begin + DAY - Duration::from_secs(1),
                errors: Vec::new(),
            },
            published_policy: PublishedPolicy {
                domain: domain.to_owned(),
                dkim_alignment: AlignmentMode::parse(&policy.dkim_alignment),
                spf_alignment: AlignmentMode::parse(&policy.spf_alignment),
                policy: parsed(&policy.policy),
                subdomain_policy: parsed(&policy.subdomain_policy),
                percentage: policy.percentage,
                failure_options: policy.failure_options.clone(),
            },
            records: observations.iter().map(to_record).collect(),
        }
    }

    async fn queue(&self, to: &EmailAddress, domain: &str, file: ReportFile) -> Result<()> {
        let host = &self.services.host_name;
        let failed = |error: eggmail_mime::MimeError| ServerError::new("the report mail failed").caused_by(error);
        let from = EmailAddress::parse(&format!("dmarc-reports@{host}"), false).map_err(ServerError::of)?;
        let mut mail = MessageBuilder::new(MessageBuilderOptions {
            message_id_domain: host.clone(),
            clock: Arc::clone(&self.services.clock),
            ..MessageBuilderOptions::default()
        });
        mail.from = Some(Mailbox::new(Some("DMARC reports"), from.clone()).map_err(failed)?);
        mail.to = vec![Mailbox::new(None, to.clone()).map_err(failed)?];
        let report_id = &file.report.metadata.report_id;
        mail.subject = Some(format!("Report Domain: {domain} Submitter: {host} Report-ID: <{report_id}>"));
        mail.text_body = Some(format!("This is an aggregate DMARC report from {host}.\r\n"));
        mail.attachments = vec![Attachment::new(&file.name, GZIP, file.content).map_err(failed)?];
        let raw = mail.build().map_err(failed)?.content;
        let now = self.services.clock.now();
        let accepted = AcceptedMessage {
            message_id: ids::new_id_at(now),
            tenant_id: Uuid::nil(),
            source: MessageSource::System,
            envelope_from: from,
            recipients: vec![AcceptedRecipient { delivery_id: ids::new_id_at(now), address: to.clone() }],
            headers_utf8: false,
            raw: raw.into(),
            received_at: now,
            expires_at: now + LIFETIME,
            idempotency: None,
            remote_address: None,
            authenticated: None,
            content: None,
            retain_raw: false,
            sending_domain: None,
            sending_domain_id: Some(Uuid::nil()),
            message_id_header: None,
            tags: Vec::new(),
        };
        self.services.storage.queue.accept(accepted).await?;
        Ok(())
    }

    fn log(&self, level: LogLevel, message: &str, error: Option<&(dyn std::error::Error + 'static)>) {
        self.services.log.write(level, LOG_SOURCE, message, error);
    }
}
