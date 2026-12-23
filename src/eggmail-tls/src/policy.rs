use std::fmt;
use std::sync::Arc;

use eggmail_core::host_names;
use eggmail_dns::TlsaRecord;

use crate::dane::{DaneLookup, TlsaRecords};
use crate::failure::{PolicyType, TlsFailure};
use crate::mta_sts::{MtaStsLookup, MtaStsMode, MtaStsPolicy};
use crate::reporting::ReportedPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum TlsLevel {
    None,
    #[default]
    May,
    Encrypt,
    Verify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsPreferences {
    pub level: TlsLevel,
    pub uses_mta_sts: bool,
    pub uses_dane: bool,
    pub requires_dane: bool,
}

impl Default for TlsPreferences {
    fn default() -> Self {
        Self { level: TlsLevel::default(), uses_mta_sts: true, uses_dane: true, requires_dane: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TlsUse {
    Disabled,
    Opportunistic,
    Required,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Validation {
    Unchecked,
    Pkix { is_enforced: bool },
    Dane { records: Vec<TlsaRecord>, reference_names: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TlsRequirements {
    pub tls: TlsUse,
    pub server_name: String,
    pub validation: Validation,
}

impl TlsRequirements {
    pub fn disabled(server_name: &str) -> Self {
        Self::new(TlsUse::Disabled, server_name, Validation::Unchecked)
    }

    pub fn opportunistic(server_name: &str) -> Self {
        Self::new(TlsUse::Opportunistic, server_name, Validation::Unchecked)
    }

    pub fn encrypted(server_name: &str) -> Self {
        Self::new(TlsUse::Required, server_name, Validation::Unchecked)
    }

    pub fn verified(server_name: &str) -> Self {
        Self::new(TlsUse::Required, server_name, Validation::Pkix { is_enforced: true })
    }

    fn new(tls: TlsUse, server_name: &str, validation: Validation) -> Self {
        Self { tls, server_name: server_name.to_owned(), validation }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TlsPolicyKind {
    Disabled,
    Opportunistic,
    Encrypt,
    Verify,
    MtaStsTesting,
    MtaStsEnforce,
    Dane,
}

impl fmt::Display for TlsPolicyKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyReason {
    pub policy_type: PolicyType,
    pub failure: Option<TlsFailure>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedHost {
    pub failure: TlsFailure,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsDecision {
    pub recipient_domain: String,
    pub mx_host: String,
    pub kind: TlsPolicyKind,
    pub requirements: TlsRequirements,
    pub blocked: Option<BlockedHost>,
    pub tolerated_failure: Option<TlsFailure>,
    pub reported_policy: ReportedPolicy,
    pub reasons: Vec<PolicyReason>,
}

impl TlsDecision {
    pub fn allows_plaintext(&self) -> bool {
        self.blocked.is_none() && self.requirements.tls != TlsUse::Required
    }
}

pub fn decide(
    recipient_domain: &str,
    mx_host: &str,
    preferences: &TlsPreferences,
    mta_sts: &MtaStsLookup,
    dane: DaneLookup,
) -> TlsDecision {
    let mx_host =
        host_names::normalize(mx_host).unwrap_or_else(|| mx_host.trim().trim_end_matches('.').to_ascii_lowercase());
    let mut draft = Draft { recipient_domain, mx_host, reasons: Vec::new() };
    if preferences.level == TlsLevel::None {
        draft.explain(PolicyType::NoPolicyFound, None, "TLS disabled by configuration; MTA-STS and DANE not used");
        let requirements = TlsRequirements::disabled(&draft.mx_host);
        return draft.finish(TlsPolicyKind::Disabled, requirements, ReportedPolicy::none());
    }

    match dane {
        DaneLookup::Usable(records) => return draft.authenticated_by_dane(records),
        DaneLookup::Unusable(records) => {
            let reason = "DANE: secure TLSA records are present but none is usable; refusing to downgrade";
            let policy = ReportedPolicy::tlsa(&records.name, &records.ignored);
            return draft.blocked_by_dane(TlsFailure::TlsaInvalid, reason, policy);
        }
        DaneLookup::Failed { failure, .. } => {
            let reason = "DANE: TLSA lookup failed; the MX cannot be used safely";
            return draft.blocked_by_dane(failure, reason, ReportedPolicy::tlsa("", &[]));
        }
        DaneLookup::NotApplicable(_) if preferences.requires_dane => {
            let reason = "DANE required by configuration but the MX has no usable TLSA policy";
            return draft.blocked_by_dane(TlsFailure::DaneRequired, reason, ReportedPolicy::tlsa("", &[]));
        }
        DaneLookup::NotApplicable(_) => {}
    }

    if let Some(failure) = mta_sts.failure {
        let detail = mta_sts.detail.as_deref().unwrap_or(failure.name());
        draft.explain(PolicyType::Sts, Some(failure), format!("MTA-STS: {detail}"));
    }

    match mta_sts.active_policy() {
        Some(policy) => draft.under_mta_sts(policy, preferences.level),
        None => draft.at_level(preferences.level),
    }
}

struct Draft<'a> {
    recipient_domain: &'a str,
    mx_host: String,
    reasons: Vec<PolicyReason>,
}

impl Draft<'_> {
    fn explain(&mut self, policy_type: PolicyType, failure: Option<TlsFailure>, message: impl Into<String>) {
        self.reasons.push(PolicyReason { policy_type, failure, message: message.into() });
    }

    fn finish(self, kind: TlsPolicyKind, requirements: TlsRequirements, policy: ReportedPolicy) -> TlsDecision {
        TlsDecision {
            recipient_domain: self.recipient_domain.to_owned(),
            mx_host: self.mx_host,
            kind,
            requirements,
            blocked: None,
            tolerated_failure: None,
            reported_policy: policy,
            reasons: self.reasons,
        }
    }

    fn authenticated_by_dane(mut self, records: TlsaRecords) -> TlsDecision {
        let message = "DANE: secure TLSA records found; MTA-STS ignored (RFC 8461 section 2)";
        self.explain(PolicyType::Tlsa, None, message);
        let policy = ReportedPolicy::tlsa(&records.name, &records.usable);
        let server_name = records.reference_names.first().unwrap_or(&self.mx_host).clone();
        let validation = Validation::Dane { records: records.usable, reference_names: records.reference_names };
        let requirements = TlsRequirements::new(TlsUse::Required, &server_name, validation);
        self.finish(TlsPolicyKind::Dane, requirements, policy)
    }

    fn blocked_by_dane(mut self, failure: TlsFailure, reason: &'static str, policy: ReportedPolicy) -> TlsDecision {
        self.explain(PolicyType::Tlsa, Some(failure), reason);
        let requirements = TlsRequirements::verified(&self.mx_host);
        let blocked = Some(BlockedHost { failure, reason });
        TlsDecision { blocked, ..self.finish(TlsPolicyKind::Dane, requirements, policy) }
    }

    fn under_mta_sts(mut self, policy: &Arc<MtaStsPolicy>, level: TlsLevel) -> TlsDecision {
        let reported = ReportedPolicy::mta_sts(policy);
        let unlisted = (!policy.allows(&self.mx_host)).then_some(TlsFailure::ValidationFailure);
        if policy.mode == MtaStsMode::Enforce {
            let reason = "MTA-STS enforce: MX host is not listed in the policy";
            if unlisted.is_some() {
                self.explain(PolicyType::Sts, unlisted, reason);
            }

            let blocked = unlisted.map(|failure| BlockedHost { failure, reason });
            let requirements = TlsRequirements::verified(&self.mx_host);
            return TlsDecision { blocked, ..self.finish(TlsPolicyKind::MtaStsEnforce, requirements, reported) };
        }

        if unlisted.is_some() {
            let message = "MTA-STS testing: MX host is not listed in the policy (delivering anyway)";
            self.explain(PolicyType::Sts, unlisted, message);
        }

        let tls = if level >= TlsLevel::Encrypt { TlsUse::Required } else { TlsUse::Opportunistic };
        let validation = Validation::Pkix { is_enforced: level == TlsLevel::Verify };
        let requirements = TlsRequirements::new(tls, &self.mx_host, validation);
        let decision = self.finish(TlsPolicyKind::MtaStsTesting, requirements, reported);
        TlsDecision { tolerated_failure: unlisted, ..decision }
    }

    fn at_level(self, level: TlsLevel) -> TlsDecision {
        let host = &self.mx_host;
        let (kind, requirements) = match level {
            TlsLevel::None => (TlsPolicyKind::Disabled, TlsRequirements::disabled(host)),
            TlsLevel::May => (TlsPolicyKind::Opportunistic, TlsRequirements::opportunistic(host)),
            TlsLevel::Encrypt => (TlsPolicyKind::Encrypt, TlsRequirements::encrypted(host)),
            TlsLevel::Verify => (TlsPolicyKind::Verify, TlsRequirements::verified(host)),
        };
        self.finish(kind, requirements, ReportedPolicy::none())
    }
}
