use std::borrow::Cow;

use time::OffsetDateTime;

use crate::canonicalization::Canonicalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DkimStatus {
    #[default]
    None,
    Pass,
    Fail,
    Neutral,
    TempError,
    PermError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DkimFailure {
    NoSignature,
    SignatureLimitExceeded,
    TooManyHeaders,
    MalformedSignature,
    UnsupportedVersion,
    UnsupportedAlgorithm,
    WeakAlgorithm,
    UnsupportedQueryMethod,
    FromNotSigned,
    InvalidIdentity,
    Expired,
    BodyLengthRejected,
    KeyNotFound,
    KeyDnsError,
    MalformedKeyRecord,
    KeyRevoked,
    KeyTooSmall,
    KeyTooLarge,
    KeyTypeMismatch,
    KeyDoesNotPermit,
    BodyHashMismatch,
    SignatureMismatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DkimResult {
    pub status: DkimStatus,
    pub failure: Option<DkimFailure>,
    pub reason: Cow<'static, str>,
    pub domain: Option<String>,
    pub selector: Option<String>,
    pub identity: Option<String>,
    pub algorithm: Option<String>,
    pub signature_prefix: Option<String>,
    pub key_bits: Option<u32>,
    pub has_weak_key: bool,
    pub has_testing_key: bool,
    pub has_body_length_limit: bool,
    pub is_body_partially_signed: bool,
    pub are_all_from_headers_signed: bool,
    pub header_canonicalization: Option<Canonicalization>,
    pub body_canonicalization: Option<Canonicalization>,
    pub signed_at: Option<OffsetDateTime>,
    pub expires_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub status: DkimStatus,
    pub failure: DkimFailure,
    pub reason: Cow<'static, str>,
}

impl DkimResult {
    pub fn is_pass(&self) -> bool {
        self.status == DkimStatus::Pass
    }

    pub(crate) fn passed(self) -> Self {
        Self { status: DkimStatus::Pass, reason: "signature verified".into(), ..self }
    }

    pub(crate) fn rejected(self, rejection: Rejection) -> Self {
        Self { status: rejection.status, failure: Some(rejection.failure), reason: rejection.reason, ..self }
    }
}

impl Rejection {
    pub(crate) fn new(status: DkimStatus, failure: DkimFailure, reason: impl Into<Cow<'static, str>>) -> Self {
        Self { status, failure, reason: reason.into() }
    }

    pub(crate) fn fail(failure: DkimFailure, reason: impl Into<Cow<'static, str>>) -> Self {
        Self::new(DkimStatus::Fail, failure, reason)
    }

    pub(crate) fn neutral(failure: DkimFailure, reason: impl Into<Cow<'static, str>>) -> Self {
        Self::new(DkimStatus::Neutral, failure, reason)
    }

    pub(crate) fn malformed(reason: impl Into<Cow<'static, str>>) -> Self {
        Self::neutral(DkimFailure::MalformedSignature, reason)
    }

    pub(crate) fn permanent(failure: DkimFailure, reason: impl Into<Cow<'static, str>>) -> Self {
        Self::new(DkimStatus::PermError, failure, reason)
    }

    pub(crate) fn temporary(failure: DkimFailure, reason: impl Into<Cow<'static, str>>) -> Self {
        Self::new(DkimStatus::TempError, failure, reason)
    }
}

impl From<Rejection> for DkimResult {
    fn from(rejection: Rejection) -> Self {
        Self::default().rejected(rejection)
    }
}
