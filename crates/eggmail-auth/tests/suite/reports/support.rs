use std::sync::Arc;

use eggmail_auth::dmarc::{
    AlignmentMode, DkimOutcome, DmarcEvaluation, DmarcEvaluator, DmarcInput, DmarcPolicy, SpfOutcome,
};
use eggmail_auth::reports::{
    AggregateCollector, AggregateReport, DkimReportResult, DkimReportStatus, Observation, PolicyOverride,
    PolicyOverrideReason, PublishedPolicy, ReportMetadata, ReportRecord, SpfReportResult,
};
use eggmail_auth::spf::{SpfIdentity, SpfStatus};
use time::OffsetDateTime;
use time::macros::datetime;

use crate::zone::zone;

pub(crate) const DAY_1: OffsetDateTime = datetime!(2026-10-11 12:00 UTC);
pub(crate) const DAY_2: OffsetDateTime = datetime!(2026-10-12 12:00 UTC);
const DEFAULT_POLICY: &str =
    "v=DMARC1; p=reject; sp=quarantine; adkim=s; pct=50; rua=mailto:agg@example.com!5m,mailto:other@example.net";

pub(crate) struct ReceivedMessage {
    pub(crate) received_at: OffsetDateTime,
    pub(crate) source_ip: &'static str,
    pub(crate) from_domain: &'static str,
    pub(crate) spf: SpfOutcome,
    pub(crate) dkim: Vec<DkimOutcome>,
    pub(crate) policy: &'static str,
    pub(crate) drawn_percentage: u8,
    pub(crate) envelope_to: Option<&'static str>,
    pub(crate) override_reasons: Vec<PolicyOverrideReason>,
}

pub(crate) struct EvaluatedMessage {
    message: ReceivedMessage,
    input: DmarcInput,
    evaluation: DmarcEvaluation,
}

impl Default for ReceivedMessage {
    fn default() -> Self {
        Self {
            received_at: DAY_1,
            source_ip: "203.0.113.5",
            from_domain: "example.com",
            spf: spf_result(SpfStatus::Pass, "example.com"),
            dkim: Vec::new(),
            policy: DEFAULT_POLICY,
            drawn_percentage: 0,
            envelope_to: None,
            override_reasons: Vec::new(),
        }
    }
}

impl ReceivedMessage {
    pub(crate) async fn evaluated(self) -> EvaluatedMessage {
        let dns = zone(&[&format!("_dmarc.example.com TXT {}", self.policy)]);
        let drawn_percentage = self.drawn_percentage;
        let evaluator = DmarcEvaluator::with_draw(dns, Arc::new(move || drawn_percentage));
        let input = DmarcInput {
            from_domain: self.from_domain.to_owned(),
            spf: self.spf.clone(),
            dkim: self.dkim.clone(),
        };
        let evaluation = evaluator.evaluate(&input).await;
        EvaluatedMessage { message: self, input, evaluation }
    }

    pub(crate) async fn add_to(self, collector: &AggregateCollector) -> bool {
        collector.add(&self.evaluated().await.observation())
    }
}

impl EvaluatedMessage {
    pub(crate) fn observation(&self) -> Observation<'_> {
        Observation {
            received_at: self.message.received_at,
            source_ip: self.message.source_ip.parse().expect("an IP address"),
            input: &self.input,
            evaluation: &self.evaluation,
            spf_identity: SpfIdentity::MailFrom,
            envelope_to: self.message.envelope_to,
            override_reasons: &self.message.override_reasons,
        }
    }
}

pub(crate) fn spf_result(status: SpfStatus, domain: &str) -> SpfOutcome {
    SpfOutcome { status, domain: Some(domain.to_owned()) }
}

pub(crate) fn dkim_outcome(domain: &str, selector: &str, has_passed: bool) -> DkimOutcome {
    DkimOutcome { domain: domain.to_owned(), selector: Some(selector.to_owned()), has_passed }
}

pub(crate) fn message_count(report: &AggregateReport) -> u64 {
    report.records.iter().map(|record| record.count).sum()
}

pub(crate) fn sample_report(record_count: usize) -> AggregateReport {
    AggregateReport {
        metadata: ReportMetadata {
            organization_name: "Receiver Inc".to_owned(),
            contact_email: "dmarc-reports@receiver.example".to_owned(),
            extra_contact_info: Some("https://receiver.example/dmarc".to_owned()),
            report_id: "report-1".to_owned(),
            begin: datetime!(2023-11-14 22:13:20 UTC),
            end: datetime!(2023-11-15 22:13:19 UTC),
            errors: Vec::new(),
        },
        published_policy: PublishedPolicy {
            domain: "example.com".to_owned(),
            dkim_alignment: AlignmentMode::Relaxed,
            spf_alignment: AlignmentMode::Strict,
            policy: DmarcPolicy::Reject,
            subdomain_policy: DmarcPolicy::Quarantine,
            percentage: 80,
            failure_options: "1".to_owned(),
        },
        records: (0..record_count).map(sample_record).collect(),
    }
}

pub(crate) fn sample_record(index: usize) -> ReportRecord {
    let is_even = index.is_multiple_of(2);
    let trusted = PolicyOverrideReason {
        kind: PolicyOverride::LocalPolicy,
        comment: Some("trusted by admin".to_owned()),
    };
    ReportRecord {
        source_ip: format!("192.0.2.{}", index % 250 + 1),
        count: index as u64 + 1,
        header_from: "example.com".to_owned(),
        envelope_from: "bounce.example.com".to_owned(),
        envelope_to: is_even.then(|| "recipient.example".to_owned()),
        disposition: if is_even { DmarcPolicy::None } else { DmarcPolicy::Reject },
        is_dkim_aligned: is_even,
        is_spf_aligned: false,
        override_reasons: if index.is_multiple_of(3) { Vec::new() } else { vec![trusted] },
        dkim_results: vec![
            DkimReportResult {
                domain: "example.com".to_owned(),
                selector: Some(format!("sel{index}")),
                status: DkimReportStatus::Pass,
                human_result: None,
            },
            DkimReportResult {
                domain: "esp.net".to_owned(),
                selector: None,
                status: DkimReportStatus::Fail,
                human_result: Some("body hash mismatch".to_owned()),
            },
        ],
        spf_results: vec![SpfReportResult {
            domain: "bounce.example.com".to_owned(),
            identity: SpfIdentity::MailFrom,
            status: SpfStatus::SoftFail,
        }],
    }
}
