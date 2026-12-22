use time::OffsetDateTime;

use crate::dmarc::{AlignmentMode, DmarcPolicy, DmarcRecord};
use crate::spf::{SpfIdentity, SpfStatus};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregateReport {
    pub metadata: ReportMetadata,
    pub published_policy: PublishedPolicy,
    pub records: Vec<ReportRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportMetadata {
    pub organization_name: String,
    pub contact_email: String,
    pub extra_contact_info: Option<String>,
    pub report_id: String,
    pub begin: OffsetDateTime,
    pub end: OffsetDateTime,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedPolicy {
    pub domain: String,
    pub dkim_alignment: AlignmentMode,
    pub spf_alignment: AlignmentMode,
    pub policy: DmarcPolicy,
    pub subdomain_policy: DmarcPolicy,
    pub percentage: u8,
    pub failure_options: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReportRecord {
    pub source_ip: String,
    pub count: u64,
    pub header_from: String,
    pub envelope_from: String,
    pub envelope_to: Option<String>,
    pub disposition: DmarcPolicy,
    pub is_dkim_aligned: bool,
    pub is_spf_aligned: bool,
    pub override_reasons: Vec<PolicyOverrideReason>,
    pub dkim_results: Vec<DkimReportResult>,
    pub spf_results: Vec<SpfReportResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PolicyOverrideReason {
    pub kind: PolicyOverride,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PolicyOverride {
    Forwarded,
    SampledOut,
    TrustedForwarder,
    MailingList,
    LocalPolicy,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DkimReportResult {
    pub domain: String,
    pub selector: Option<String>,
    pub status: DkimReportStatus,
    pub human_result: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DkimReportStatus {
    #[default]
    None,
    Pass,
    Fail,
    Policy,
    Neutral,
    TempError,
    PermError,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpfReportResult {
    pub domain: String,
    pub identity: SpfIdentity,
    pub status: SpfStatus,
}

impl PublishedPolicy {
    pub fn of(domain: &str, record: &DmarcRecord) -> Self {
        Self {
            domain: domain.to_owned(),
            dkim_alignment: record.dkim_alignment,
            spf_alignment: record.spf_alignment,
            policy: record.policy,
            subdomain_policy: record.policy_for_subdomains(),
            percentage: record.percentage,
            failure_options: record.failure_options.clone(),
        }
    }
}

impl PolicyOverride {
    pub const ALL: [Self; 6] = [
        Self::Forwarded,
        Self::SampledOut,
        Self::TrustedForwarder,
        Self::MailingList,
        Self::LocalPolicy,
        Self::Other,
    ];

    pub fn parse(name: &str) -> Self {
        Self::ALL.into_iter().find(|kind| kind.name().eq_ignore_ascii_case(name)).unwrap_or(Self::Other)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Forwarded => "forwarded",
            Self::SampledOut => "sampled_out",
            Self::TrustedForwarder => "trusted_forwarder",
            Self::MailingList => "mailing_list",
            Self::LocalPolicy => "local_policy",
            Self::Other => "other",
        }
    }
}

impl DkimReportStatus {
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::Pass,
        Self::Fail,
        Self::Policy,
        Self::Neutral,
        Self::TempError,
        Self::PermError,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Policy => "policy",
            Self::Neutral => "neutral",
            Self::TempError => "temperror",
            Self::PermError => "permerror",
        }
    }
}
