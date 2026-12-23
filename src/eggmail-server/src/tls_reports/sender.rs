use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::{EmailAddress, LogLevel, MtaLog, ids};
use eggmail_dns::DnsResolver;
use eggmail_mime::{Attachment, Mailbox, MessageBuilder, MessageBuilderOptions};
use eggmail_storage::Storage;
use eggmail_storage::records::{AcceptedMessage, AcceptedRecipient, Lease, MessageSource};
use eggmail_tls::reporting::{
    DomainTotals, GZIP_MEDIA_TYPE, HttpsReportSender, ReportEndpoint, TlsReport, TlsReporter, find_endpoints,
};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::LOG_SOURCE;
use super::journal::{PendingReport, TlsReportJournal};
use crate::error::Result;

pub const LEASE_NAME: &str = "tls-rpt-sender";
pub const MAX_ATTEMPTS: i64 = 6;

const LEASE: Duration = Duration::from_secs(10 * 60);
const MAX_BUCKETS_PER_RUN: usize = 20_000;
const REPORT_MAIL_LIFETIME: Duration = Duration::from_secs(2 * 24 * 60 * 60);

pub struct TlsReportServices {
    pub storage: Arc<Storage>,
    pub dns: Arc<dyn DnsResolver>,
    pub https: HttpsReportSender,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
}

pub struct TlsReportSender {
    journal: Arc<TlsReportJournal>,
    services: TlsReportServices,
    reporter: TlsReporter,
    host_name: String,
    owner: String,
    running: Mutex<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Sent,
    NotWanted,
}

impl TlsReportSender {
    pub fn new(journal: Arc<TlsReportJournal>, services: TlsReportServices, host_name: &str, contact: &str) -> Self {
        let reporter = TlsReporter {
            organization: host_name.to_owned(),
            contact: contact.to_owned(),
            submitter: host_name.to_owned(),
        };
        let owner = format!("tls-rpt-{}", ids::compact(ids::new_id()));
        Self { journal, services, reporter, host_name: host_name.to_owned(), owner, running: Mutex::new(()) }
    }

    pub async fn run_once(&self) -> Result<usize> {
        let _only_one = self.running.lock().await;
        self.journal.flush().await?;
        let config = &self.services.storage.config;
        let Some(lease) = config.acquire_lease(LEASE_NAME, &self.owner, LEASE, self.services.clock.now()).await? else {
            return Ok(0);
        };

        let sent = self.send_completed(&lease).await;
        config.release_lease(LEASE_NAME, &self.owner).await?;
        sent
    }

    async fn send_completed(&self, lease: &Lease) -> Result<usize> {
        let mut sent = 0;
        for pending in self.journal.completed(MAX_BUCKETS_PER_RUN).await? {
            let now = self.services.clock.now();
            if !self.services.storage.config.renew_lease(lease, LEASE, now).await? {
                self.warn("lost the TLS-RPT sender lease; stopping this run", None);
                break;
            }

            match self.send(&pending.totals).await {
                Ok(outcome) => {
                    self.journal.complete(&pending).await?;
                    sent += usize::from(outcome == Outcome::Sent);
                }
                Err(error) => {
                    self.warn(&format!("report for {} failed", pending.totals.domain), Some(&*error));
                    self.retry_later(&pending).await?;
                }
            }
        }

        Ok(sent)
    }

    async fn retry_later(&self, pending: &PendingReport) -> Result<()> {
        if pending.attempts + 1 >= MAX_ATTEMPTS {
            self.journal.complete(pending).await
        } else {
            self.journal.retry_later(pending).await
        }
    }

    async fn send(&self, totals: &DomainTotals) -> Result<Outcome, Box<dyn Error + Send + Sync>> {
        let Some(endpoints) = find_endpoints(&*self.services.dns, &totals.domain).await else {
            return Ok(Outcome::NotWanted);
        };
        let start_of_day = totals.day.midnight().assume_utc();
        let report = self.reporter.report(totals, &ids::compact(ids::new_id_at(start_of_day)))?;
        let mut problem: Box<dyn Error + Send + Sync> = "The domain's report record names no endpoint.".into();
        for endpoint in &endpoints {
            match self.send_to(endpoint, &report).await {
                Ok(()) => return Ok(Outcome::Sent),
                Err(error) => problem = error,
            }
        }

        Err(problem)
    }

    async fn send_to(&self, endpoint: &ReportEndpoint, report: &TlsReport) -> Result<(), Box<dyn Error + Send + Sync>> {
        match endpoint {
            ReportEndpoint::Https(url) => Ok(self.services.https.send(url, &report.compressed).await?),
            ReportEndpoint::Mailbox(address) => self.queue_mail(address, report).await,
        }
    }

    async fn queue_mail(&self, to: &str, report: &TlsReport) -> Result<(), Box<dyn Error + Send + Sync>> {
        let recipient = EmailAddress::parse(to, false)?;
        let sender = EmailAddress::parse(&format!("tls-rpt@{}", self.host_name), false)?;
        let raw = self.report_mail(sender.clone(), recipient.clone(), report)?;
        let now = self.services.clock.now();
        let accepted = AcceptedMessage {
            message_id: ids::new_id_at(now),
            tenant_id: Uuid::nil(),
            source: MessageSource::System,
            envelope_from: sender,
            recipients: vec![AcceptedRecipient { delivery_id: ids::new_id_at(now), address: recipient }],
            headers_utf8: false,
            raw: raw.into(),
            received_at: now,
            expires_at: now + REPORT_MAIL_LIFETIME,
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

    fn report_mail(
        &self,
        from: EmailAddress,
        to: EmailAddress,
        report: &TlsReport,
    ) -> Result<Vec<u8>, eggmail_mime::MimeError> {
        let host = &self.host_name;
        let mut mail = MessageBuilder::new(MessageBuilderOptions {
            message_id_domain: host.clone(),
            clock: Arc::clone(&self.services.clock),
            ..MessageBuilderOptions::default()
        });
        mail.from = Some(Mailbox::new(Some("TLS-RPT"), from)?);
        mail.to = vec![Mailbox::new(None, to)?];
        mail.subject = Some(format!("Report Domain: {} Submitter: {host} Report-ID: <{}>", report.domain, report.id));
        mail.text_body = Some(format!("This is an aggregate TLS report from {host}.\r\n"));
        mail.attachments = vec![Attachment::new(&report.file_name, GZIP_MEDIA_TYPE, report.compressed.clone())?];
        mail.add_header("TLS-Report-Domain", &report.domain)?;
        mail.add_header("TLS-Report-Submitter", host)?;
        Ok(mail.build()?.content)
    }

    fn warn(&self, text: &str, error: Option<&(dyn Error + 'static)>) {
        self.services.log.write(LogLevel::Warning, LOG_SOURCE, text, error);
    }
}
