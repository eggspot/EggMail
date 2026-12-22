use std::borrow::Cow;
use std::net::IpAddr;

use eggmail_dkim::DkimFailure;

use crate::authentication_results::MethodResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArcChainStatus {
    #[default]
    None,
    Pass,
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcFailure {
    TooManyHeaders,
    TooManyInstances,
    HeaderTooLong,
    MalformedHeader,
    DuplicateInstance,
    IncompleteSet,
    InstanceGap,
    InvalidChainValidationStatus,
    ChainFailedUpstream,
    UnsupportedAlgorithm,
    TooManyKeyLookups,
    UnusableKey(DkimFailure),
    BodyHashMismatch,
    MessageSignatureMismatch,
    SealMismatch,
    TimedOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArcChainResult {
    pub status: ArcChainStatus,
    pub reason: Cow<'static, str>,
    pub failure: Option<ArcFailure>,
    pub instance_count: usize,
    pub failed_instance: Option<usize>,
    pub oldest_passing_instance: Option<usize>,
    pub seal_domains: Vec<String>,
}

impl ArcChainStatus {
    pub fn parse(name: &str) -> Option<Self> {
        [Self::None, Self::Pass, Self::Fail].into_iter().find(|status| status.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pass => "pass",
            Self::Fail => "fail",
        }
    }
}

impl ArcChainResult {
    pub fn without_sets() -> Self {
        Self { reason: "message has no ARC sets".into(), ..Self::default() }
    }

    pub fn failed(failure: ArcFailure, reason: impl Into<Cow<'static, str>>) -> Self {
        Self { status: ArcChainStatus::Fail, reason: reason.into(), failure: Some(failure), ..Self::default() }
    }

    pub fn is_pass(&self) -> bool {
        self.status == ArcChainStatus::Pass
    }

    pub fn is_transient(&self) -> bool {
        matches!(self.failure, Some(ArcFailure::UnusableKey(DkimFailure::KeyDnsError) | ArcFailure::TimedOut))
    }

    pub fn to_method_result(&self, remote_ip: Option<IpAddr>) -> MethodResult {
        let mut result = MethodResult::known("arc", self.status.name());
        if self.status == ArcChainStatus::Fail && !self.reason.is_empty() {
            result = result.with_reason(&self.reason);
        }

        if let Some(oldest) = self.oldest_passing_instance.filter(|_| self.is_pass()) {
            result = result.with_known("header", "oldest-pass", &oldest.to_string());
        }

        match remote_ip {
            Some(ip) => result.with_known("smtp", "remote-ip", &ip.to_canonical().to_string()),
            None => result,
        }
    }
}
