use std::io::Read as _;
use std::sync::Arc;

use eggmail_core::ids;
use eggmail_mime::MimeMessage;
use eggmail_server::tls_reports::{
    COMPLETION_GRACE, LEASE_NAME, MAX_ATTEMPTS, MAX_REPORT_AGE_DAYS, PendingReport, TlsReportJournal, TlsReportSender,
    TlsReportServices,
};
use eggmail_storage::records::{ClaimedDelivery, MessageSource, TlsReportBucket};
use eggmail_testkit::{ScriptedHttps, StaticDns, https_response};
use eggmail_tls::TlsFailure;
use eggmail_tls::reporting::{FailedSession, HttpsReportSender, ReportLimits, ReportedPolicy, TlsReportCollector};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::datetime;

use crate::stores::{DAY, HOUR, MINUTE, TestStore, only};

const DOMAIN: &str = "example.net";
const REPORTS_BY_MAIL: &str = "v=TLSRPTv1; rua=mailto:tlsrpt@example.net";
const REPORTS_BY_HTTPS: &str = "v=TLSRPTv1; rua=https://reports.example.net/tlsrpt";

pub(crate) struct Reporting {
    pub(crate) store: TestStore,
    pub(crate) dns: Arc<StaticDns>,
    pub(crate) https: Arc<ScriptedHttps>,
}

pub(crate) struct Process {
    pub(crate) collector: Arc<TlsReportCollector>,
    journal: Arc<TlsReportJournal>,
    sender: TlsReportSender,
}

impl Reporting {
    fn answering(store: TestStore, record: &str, status: u16) -> Self {
        let dns = Arc::new(StaticDns::default());
        dns.txt(&format!("_smtp._tls.{DOMAIN}"), record);
        Self { store, dns, https: ScriptedHttps::answering(move |_| Ok(https_response(status, "", ""))) }
    }

    fn by_mail(store: TestStore) -> Self {
        Self::answering(store, REPORTS_BY_MAIL, 500)
    }

    pub(crate) fn start(&self) -> Process {
        let (collector, journal) = journal_of(&self.store);
        let services = TlsReportServices {
            storage: Arc::clone(&self.store.storage),
            dns: self.dns.clone(),
            https: HttpsReportSender::new(self.https.clone()),
            clock: self.store.clock.clone(),
            log: self.store.log.clone(),
        };
        let sender = TlsReportSender::new(Arc::clone(&journal), services, "egg.test", "postmaster@egg.test");
        Process { collector, journal, sender }
    }

    async fn queued_report(&self) -> (ClaimedDelivery, String, Value) {
        let delivery = only(self.store.claim_deliveries().await);
        let raw = self.store.queued_message(delivery.message_id).await;
        let (file_name, report) = attached_report(raw.as_bytes());
        assert!(file_name.starts_with("egg.test!example.net!"), "{file_name}");
        assert!(file_name.ends_with(".json.gz"), "{file_name}");
        (delivery, raw, report)
    }
}

pub(crate) fn attached_report(raw: &[u8]) -> (String, Value) {
    let message = MimeMessage::parse(raw);
    let attachment = message.root().parts().find(|part| part.file_name().is_some()).expect("the report is attached");
    let file_name = attachment.file_name().expect("the report has a file name").to_string();
    (file_name, unpacked_report(&attachment.decoded_body()))
}

pub(crate) fn unpacked_report(compressed: &[u8]) -> Value {
    let mut text = String::new();
    GzDecoder::new(compressed).read_to_string(&mut text).expect("the report is compressed JSON");
    serde_json::from_str(&text).expect("the report is JSON")
}

impl Process {
    pub(crate) async fn run(&self) -> usize {
        self.sender.run_once().await.expect("the run succeeds")
    }

    pub(crate) async fn flush(&self) -> usize {
        self.journal.flush().await.expect("the counters are written")
    }
}

fn journal_of(store: &TestStore) -> (Arc<TlsReportCollector>, Arc<TlsReportJournal>) {
    let collector = Arc::new(TlsReportCollector::new(store.clock.clone(), ReportLimits::default()));
    let journal = journal_for(store, &collector);
    (collector, journal)
}

fn journal_for(store: &TestStore, collector: &Arc<TlsReportCollector>) -> Arc<TlsReportJournal> {
    let config = store.config.clone();
    Arc::new(TlsReportJournal::new(Arc::clone(collector), config, store.clock.clone(), store.log.clone()))
}

fn policy() -> ReportedPolicy {
    ReportedPolicy::tlsa("_25._tcp.mx.example.net", &[])
}

pub(crate) fn record_success(collector: &TlsReportCollector, domain: &str) {
    collector.record_success(domain, &policy());
}

pub(crate) fn record_expired_certificate(collector: &TlsReportCollector, domain: &str) {
    let session = FailedSession {
        failure: TlsFailure::CertificateExpired,
        mx_host: "mx.example.net".to_owned(),
        sending_address: None,
        receiving_address: Some("192.0.2.1".parse().expect("an address")),
        information: None,
    };
    collector.record_failure(domain, &policy(), session);
}

fn successes_of(report: &PendingReport) -> (&str, u64) {
    (&report.totals.domain, report.totals.policies.iter().map(|policy| policy.successes).sum())
}

async fn stored(store: &TestStore) -> Vec<TlsReportBucket> {
    store.config.tls_report_buckets(i64::MAX, 100).await.expect("the counters are readable")
}

async fn queued_count(store: &TestStore) -> i64 {
    store.queue.statistics().await.expect("the queue is readable").queued
}

async fn completed(journal: &TlsReportJournal, max_buckets: usize) -> Vec<PendingReport> {
    journal.completed(max_buckets).await.expect("the counters are readable")
}

fn at(store: &TestStore, now: OffsetDateTime) {
    store.clock.set_wall_clock(now);
}

on_both_stores! {
    async fn a_completed_day_is_reported_by_mail_through_the_normal_queue(store) {
        let reporting = Reporting::by_mail(store);
        let process = reporting.start();
        record_success(&process.collector, DOMAIN);
        record_success(&process.collector, DOMAIN);
        record_expired_certificate(&process.collector, DOMAIN);
        record_success(&process.collector, "quiet.example");
        reporting.store.pass(DAY);

        assert_eq!(process.run().await, 1);

        let (delivery, raw, report) = reporting.queued_report().await;
        assert_eq!(delivery.recipient.as_str(), "tlsrpt@example.net");
        assert_eq!(delivery.envelope_from.as_str(), "tls-rpt@egg.test");
        assert_eq!(delivery.source, MessageSource::System);
        assert!(raw.contains("Report Domain: example.net"), "{raw}");
        assert!(raw.contains("TLS-Report-Domain: example.net\r\n"), "{raw}");
        assert!(raw.contains("TLS-Report-Submitter: egg.test\r\n"), "{raw}");
        assert_eq!(report["organization-name"], "egg.test");
        assert_eq!(report["contact-info"], "postmaster@egg.test");
        let summary = &report["policies"][0]["summary"];
        assert_eq!(*summary, json!({ "total-successful-session-count": 2, "total-failure-session-count": 1 }));
        assert_eq!(report["policies"][0]["failure-details"][0]["result-type"], "certificate-expired");

        assert_eq!(process.run().await, 0);
        assert!(stored(&reporting.store).await.is_empty());
    }

    async fn a_report_goes_to_the_first_endpoint_that_takes_it(store) {
        let both = "v=TLSRPTv1; rua=https://reports.example.net/tlsrpt,mailto:tlsrpt@example.net";
        let reporting = Reporting::answering(store, both, 500);
        let process = reporting.start();
        record_success(&process.collector, DOMAIN);
        reporting.store.pass(DAY);
        assert_eq!(process.run().await, 1);
        assert_eq!(reporting.https.request_count(), 1);
        assert_eq!(queued_count(&reporting.store).await, 1);

        reporting.https.answer_with(|_| Ok(https_response(200, "", "")));
        record_success(&process.collector, DOMAIN);
        reporting.store.pass(DAY);
        assert_eq!(process.run().await, 1);
        assert_eq!(reporting.https.request_count(), 2);
        assert_eq!(queued_count(&reporting.store).await, 1);
    }

    async fn an_undeliverable_report_is_retried_until_the_attempts_are_used_up(store) {
        let reporting = Reporting::answering(store, REPORTS_BY_HTTPS, 500);
        let process = reporting.start();
        record_success(&process.collector, DOMAIN);
        reporting.store.pass(DAY);

        for _ in 0..MAX_ATTEMPTS + 3 {
            assert_eq!(process.run().await, 0);
        }

        assert_eq!(i64::try_from(reporting.https.request_count()), Ok(MAX_ATTEMPTS));
        assert!(stored(&reporting.store).await.is_empty());
        let line = "Warning tlsrpt: report for example.net failed".to_owned();
        assert!(reporting.store.logged().contains(&line));
    }

    async fn restarts_do_not_reset_the_attempts(store) {
        let reporting = Reporting::answering(store, REPORTS_BY_HTTPS, 500);
        let first = reporting.start();
        record_success(&first.collector, DOMAIN);
        reporting.store.pass(DAY);
        assert_eq!(first.run().await, 0);
        assert_eq!(only(stored(&reporting.store).await).attempts, 1);

        for _ in 0..MAX_ATTEMPTS + 2 {
            assert_eq!(reporting.start().run().await, 0);
        }

        assert_eq!(i64::try_from(reporting.https.request_count()), Ok(MAX_ATTEMPTS));
        assert!(stored(&reporting.store).await.is_empty());
    }

    async fn counters_flushed_before_a_restart_are_reported_as_one_report(store) {
        let reporting = Reporting::by_mail(store);
        let before = reporting.start();
        for _ in 0..2 {
            record_success(&before.collector, DOMAIN);
            record_expired_certificate(&before.collector, DOMAIN);
            assert_eq!(before.flush().await, 1);
            reporting.store.pass(3 * HOUR);
        }
        assert_eq!(stored(&reporting.store).await.len(), 2);
        drop(before);

        at(&reporting.store, datetime!(2026-10-13 02:00 UTC));
        assert_eq!(reporting.start().run().await, 1);

        let (_, _, report) = reporting.queued_report().await;
        let result = &report["policies"][0];
        assert_eq!(result["summary"]["total-successful-session-count"], 2);
        assert_eq!(result["summary"]["total-failure-session-count"], 2);
        assert_eq!(result["failure-details"].as_array().map(Vec::len), Some(1));
        assert_eq!(result["failure-details"][0]["failed-session-count"], 2);
        assert_eq!(result["failure-details"][0]["receiving-ip"], "192.0.2.1");
        assert_eq!(report["date-range"]["start-datetime"], "2026-10-12T00:00:00Z");
    }

    async fn the_counters_of_today_are_kept_until_the_day_is_over(store) {
        let reporting = Reporting::by_mail(store);
        let process = reporting.start();
        record_success(&process.collector, DOMAIN);

        assert_eq!(process.run().await, 0);
        assert_eq!(stored(&reporting.store).await.len(), 1);

        reporting.store.pass(DAY);
        assert_eq!(process.run().await, 1);
    }

    async fn only_one_replica_sends_reports_at_a_time(store) {
        let reporting = Reporting::by_mail(store);
        let process = reporting.start();
        record_success(&process.collector, DOMAIN);
        reporting.store.pass(DAY);
        let now = reporting.store.now();
        let other = reporting.store.config.acquire_lease(LEASE_NAME, "another-replica", 30 * MINUTE, now).await;
        assert!(other.expect("the lease store works").is_some());

        assert_eq!(process.run().await, 0);
        assert_eq!(stored(&reporting.store).await.len(), 1);

        reporting.store.pass(31 * MINUTE);
        assert_eq!(process.run().await, 1);
    }

    async fn counters_that_cannot_be_written_stay_in_memory(store) {
        let (collector, journal) = journal_of(&store);
        record_success(&collector, DOMAIN);
        record_expired_certificate(&collector, DOMAIN);
        store.storage.close().await;
        assert!(journal.flush().await.is_err());

        let store = store.reopen().await;
        assert!(stored(&store).await.is_empty());
        let journal = journal_for(&store, &collector);
        assert_eq!(journal.flush().await.expect("the counters are written"), 1);
        store.pass(DAY);

        let report = only(completed(&journal, 10).await);
        let policy = only(report.totals.policies);
        assert_eq!((policy.successes, policy.failures), (1, 1));
    }

    async fn counters_older_than_a_week_are_dropped(store) {
        let reporting = Reporting::by_mail(store);
        let process = reporting.start();
        record_success(&process.collector, DOMAIN);
        assert_eq!(process.flush().await, 1);

        let days = u32::try_from(MAX_REPORT_AGE_DAYS + 1).expect("a few days");
        reporting.store.pass(DAY * days);

        assert_eq!(process.run().await, 0);
        assert!(stored(&reporting.store).await.is_empty());
        assert!(reporting.store.claim_deliveries().await.is_empty());
        let line = "Information tlsrpt: dropping 1 TLS-RPT counter row(s) older than 7 days".to_owned();
        assert!(reporting.store.logged().contains(&line));
    }

    async fn a_limited_read_never_hands_out_half_a_report(store) {
        let (collector, journal) = journal_of(&store);
        for _ in 0..3 {
            record_success(&collector, "a.example");
            record_success(&collector, "b.example");
            store.pass(MINUTE);
            assert_eq!(journal.flush().await.expect("the counters are written"), 2);
        }
        at(&store, datetime!(2026-10-13 01:00 UTC));

        let first = only(completed(&journal, 4).await);
        assert_eq!(successes_of(&first), ("a.example", 3));
        journal.complete(&first).await.expect("the counters are removed");
        let second = only(completed(&journal, 4).await);
        assert_eq!(successes_of(&second), ("b.example", 3));
        assert_eq!(second.bucket_count(), 3);
    }

    async fn a_late_flush_joins_the_report_of_its_day(store) {
        at(&store, datetime!(2026-10-12 23:59 UTC));
        let (collector, journal) = journal_of(&store);
        record_success(&collector, "a.example");
        assert_eq!(journal.flush().await.expect("the counters are written"), 1);

        at(&store, datetime!(2026-10-13 00:05 UTC));
        assert!(completed(&journal, 100).await.is_empty());
        store.pass(COMPLETION_GRACE);
        assert_eq!(completed(&journal, 100).await.len(), 1);
    }

    async fn an_unreadable_row_does_not_block_other_reports(store) {
        let reporting = Reporting::by_mail(store);
        let process = reporting.start();
        record_success(&process.collector, DOMAIN);
        assert_eq!(process.flush().await, 1);
        let written = only(stored(&reporting.store).await);
        let broken = TlsReportBucket {
            id: ids::new_id(),
            policy_domain: "broken.example".to_owned(),
            data_json: "{ not json".to_owned(),
            ..written
        };
        reporting.store.config.add_tls_report_buckets(&[broken]).await.expect("the row is written");
        reporting.store.pass(DAY);

        assert_eq!(process.run().await, 1);
        assert!(stored(&reporting.store).await.is_empty());
        let line = "Warning tlsrpt: dropping an unreadable TLS-RPT counter row for broken.example".to_owned();
        assert!(reporting.store.logged().contains(&line));
    }
}
