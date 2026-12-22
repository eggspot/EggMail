use std::sync::Arc;

use eggmail_core::email_address::is_valid_host_name;
use eggmail_dns::{DnsResolver, RecordType};

use crate::dmarc::record::{AlignmentMode, DmarcPolicy, DmarcRecord, is_dmarc_record};
use crate::public_suffixes::PublicSuffixList;
use crate::spf::SpfStatus;

pub type PercentageDraw = Arc<dyn Fn() -> u8 + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DmarcStatus {
    #[default]
    None,
    Pass,
    Fail,
    TempError,
    PermError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmarcInput {
    pub from_domain: String,
    pub spf: SpfOutcome,
    pub dkim: Vec<DkimOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpfOutcome {
    pub status: SpfStatus,
    pub domain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DkimOutcome {
    pub domain: String,
    pub selector: Option<String>,
    pub has_passed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyLookup {
    Found(Box<DiscoveredPolicy>),
    NotFound { reason: String },
    TemporaryError { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPolicy {
    pub record: DmarcRecord,
    pub domain: String,
    pub is_organizational: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignmentResult {
    pub is_authenticated: bool,
    pub is_aligned: bool,
    pub domain: Option<String>,
    pub mode: AlignmentMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmarcEvaluation {
    pub status: DmarcStatus,
    pub disposition: DmarcPolicy,
    pub applied_policy: Option<DmarcPolicy>,
    pub from_domain: String,
    pub policy_domain: Option<String>,
    pub organizational_domain: String,
    pub used_organizational_record: bool,
    pub applied_subdomain_policy: bool,
    pub is_sampled_out: bool,
    pub record: Option<DmarcRecord>,
    pub spf: Option<AlignmentResult>,
    pub dkim: Option<AlignmentResult>,
    pub reason: Option<String>,
}

pub struct DmarcEvaluator {
    dns: Arc<dyn DnsResolver>,
    draw_percentage: PercentageDraw,
}

impl DmarcStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::TempError => "temperror",
            Self::PermError => "permerror",
        }
    }
}

impl DmarcEvaluation {
    pub fn without_policy(status: DmarcStatus, from_domain: &str, reason: &str) -> Self {
        Self {
            status,
            disposition: DmarcPolicy::None,
            applied_policy: None,
            from_domain: from_domain.to_owned(),
            policy_domain: None,
            organizational_domain: PublicSuffixList::bundled().organizational_domain(from_domain),
            used_organizational_record: false,
            applied_subdomain_policy: false,
            is_sampled_out: false,
            record: None,
            spf: None,
            dkim: None,
            reason: Some(reason.to_owned()),
        }
    }
}

impl DmarcEvaluator {
    pub fn new(dns: Arc<dyn DnsResolver>) -> Self {
        Self::with_draw(dns, Arc::new(random_percentage))
    }

    pub fn with_draw(dns: Arc<dyn DnsResolver>, draw_percentage: PercentageDraw) -> Self {
        Self { dns, draw_percentage }
    }

    pub async fn evaluate(&self, input: &DmarcInput) -> DmarcEvaluation {
        let lookup = self.find_policy(&input.from_domain).await;
        self.apply(input, &lookup)
    }

    pub async fn find_policy(&self, from_domain: &str) -> PolicyLookup {
        let Some(from) = normalize_checked(from_domain) else {
            return PolicyLookup::NotFound { reason: "From domain is not a valid domain name".to_owned() };
        };
        if let Some(lookup) = self.policy_at(&from, false).await {
            return lookup;
        }

        let organizational = PublicSuffixList::bundled().organizational_domain(&from);
        let fallback = if organizational == from { None } else { self.policy_at(&organizational, true).await };
        fallback.unwrap_or_else(|| PolicyLookup::NotFound { reason: "no DMARC record".to_owned() })
    }

    async fn policy_at(&self, domain: &str, is_organizational: bool) -> Option<PolicyLookup> {
        let name = format!("_dmarc.{domain}");
        let Some(response) =
            self.dns.query(&name, RecordType::TXT).await.ok().filter(|response| response.is_conclusive())
        else {
            return Some(PolicyLookup::TemporaryError { reason: format!("DNS error looking up {name}") });
        };
        let mut records = response.answers.iter().filter_map(|record| record.text()).filter(|text| is_dmarc_record(text));
        let text = records.next()?;
        if records.next().is_some() {
            return Some(PolicyLookup::NotFound { reason: format!("multiple DMARC records at {name}") });
        }

        Some(match DmarcRecord::parse(text) {
            Ok(record) => {
                PolicyLookup::Found(Box::new(DiscoveredPolicy { record, domain: domain.to_owned(), is_organizational }))
            }
            Err(error) => PolicyLookup::NotFound { reason: format!("invalid DMARC record: {error}") },
        })
    }

    pub fn apply(&self, input: &DmarcInput, lookup: &PolicyLookup) -> DmarcEvaluation {
        let Some(from) = normalize_checked(&input.from_domain) else {
            let reason = "From domain is not a valid domain name";
            let from = input.from_domain.trim().to_lowercase();
            return DmarcEvaluation::without_policy(DmarcStatus::PermError, &from, reason);
        };
        match lookup {
            PolicyLookup::Found(policy) => self.apply_policy(input, from, policy),
            PolicyLookup::NotFound { reason } => {
                DmarcEvaluation::without_policy(DmarcStatus::None, &from, reason)
            }
            PolicyLookup::TemporaryError { reason } => {
                DmarcEvaluation::without_policy(DmarcStatus::TempError, &from, reason)
            }
        }
    }

    fn apply_policy(&self, input: &DmarcInput, from: String, policy: &DiscoveredPolicy) -> DmarcEvaluation {
        let record = &policy.record;
        let spf = align_spf(&input.spf, &from, record.spf_alignment);
        let dkim = align_dkim(&input.dkim, &from, record.dkim_alignment);
        let organizational_domain = PublicSuffixList::bundled().organizational_domain(&from);
        let applied_subdomain_policy = policy.is_organizational && from != organizational_domain;
        let applied = if applied_subdomain_policy { record.policy_for_subdomains() } else { record.policy };
        let has_passed = spf.is_aligned || dkim.is_aligned;
        let is_sampled_out = !has_passed && self.is_outside_sample(applied, record.percentage);
        let disposition = match (has_passed, is_sampled_out) {
            (true, _) => DmarcPolicy::None,
            (false, true) => applied.next_lower(),
            (false, false) => applied,
        };
        DmarcEvaluation {
            status: if has_passed { DmarcStatus::Pass } else { DmarcStatus::Fail },
            disposition,
            applied_policy: Some(applied),
            from_domain: from,
            policy_domain: Some(policy.domain.clone()),
            organizational_domain,
            used_organizational_record: policy.is_organizational,
            applied_subdomain_policy,
            is_sampled_out,
            record: Some(record.clone()),
            spf: Some(spf),
            dkim: Some(dkim),
            reason: None,
        }
    }

    fn is_outside_sample(&self, policy: DmarcPolicy, percentage: u8) -> bool {
        policy != DmarcPolicy::None && percentage < 100 && (self.draw_percentage)() >= percentage
    }
}

pub fn is_aligned(authenticated_domain: &str, from_domain: &str, mode: AlignmentMode) -> bool {
    let (authenticated, from) = (normalize(authenticated_domain), normalize(from_domain));
    if authenticated.is_empty() || from.is_empty() {
        return false;
    }

    match mode {
        AlignmentMode::Strict => authenticated == from,
        AlignmentMode::Relaxed => PublicSuffixList::bundled().have_same_organizational_domain(&authenticated, &from),
    }
}

fn align_spf(spf: &SpfOutcome, from: &str, mode: AlignmentMode) -> AlignmentResult {
    let domain = spf.domain.as_deref().map(normalize).filter(|domain| !domain.is_empty());
    let is_authenticated = spf.status == SpfStatus::Pass && domain.is_some();
    let is_aligned = is_authenticated && domain.as_deref().is_some_and(|domain| is_aligned(domain, from, mode));
    AlignmentResult { is_authenticated, is_aligned, domain, mode }
}

fn align_dkim(outcomes: &[DkimOutcome], from: &str, mode: AlignmentMode) -> AlignmentResult {
    let passed: Vec<String> = outcomes
        .iter()
        .filter(|outcome| outcome.has_passed)
        .map(|outcome| normalize(&outcome.domain))
        .filter(|domain| !domain.is_empty())
        .collect();
    let aligned = passed.iter().find(|domain| is_aligned(domain, from, mode));
    AlignmentResult {
        is_authenticated: !passed.is_empty(),
        is_aligned: aligned.is_some(),
        domain: aligned.or(passed.first()).cloned(),
        mode,
    }
}

fn normalize(domain: &str) -> String {
    let domain = domain.trim();
    domain.strip_suffix('.').unwrap_or(domain).to_lowercase()
}

fn normalize_checked(domain: &str) -> Option<String> {
    Some(normalize(domain)).filter(|domain| is_valid_host_name(domain))
}

fn random_percentage() -> u8 {
    const UNBIASED_VALUES: u8 = 200;
    let mut byte = [0];
    loop {
        if aws_lc_rs::rand::fill(&mut byte).is_err() {
            return 0;
        }

        if byte[0] < UNBIASED_VALUES {
            return byte[0] % 100;
        }
    }
}
