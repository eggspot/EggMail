use std::borrow::Cow;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::response::{IntoResponse, Response};
use eggmail_core::secrets::SecretError;
use eggmail_storage::{StorageError, StorageErrorKind};
use http::{HeaderValue, StatusCode, header};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::error::ServerError;
use crate::stored_bodies::BodyUnavailable;
use crate::submission::{SubmissionError, SubmissionRefusal};

const PROBLEM_TYPE_BASE: &str = "https://eggmail.example/problems/";
const RETRY_WHEN_NOT_READY: Duration = Duration::from_secs(5);
const CONTENT_TYPE: HeaderValue = HeaderValue::from_static("application/problem+json");

macro_rules! error_codes {
    ($($code:ident => $status:ident, $name:literal, $title:literal;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorCode {
            $($code,)+
        }

        impl ErrorCode {
            pub const ALL: &[Self] = &[$(Self::$code,)+];

            pub fn status(self) -> StatusCode {
                match self {
                    $(Self::$code => StatusCode::$status,)+
                }
            }

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$code => $name,)+
                }
            }

            pub fn title(self) -> &'static str {
                match self {
                    $(Self::$code => $title,)+
                }
            }
        }
    };
}

error_codes! {
    Unauthorized => UNAUTHORIZED, "unauthorized", "Unauthorized";
    Forbidden => FORBIDDEN, "forbidden", "Forbidden";
    NotFound => NOT_FOUND, "not_found", "Not found";
    ValidationFailed => BAD_REQUEST, "validation_failed", "Validation failed";
    RateLimited => TOO_MANY_REQUESTS, "rate_limited", "Too many requests";
    DomainNotVerified => FORBIDDEN, "domain_not_verified", "Domain not verified";
    PayloadTooLarge => PAYLOAD_TOO_LARGE, "payload_too_large", "Payload too large";
    IdempotencyConflict => CONFLICT, "idempotency_conflict", "Idempotency conflict";
    HistoryNotRecorded => GONE, "history_not_recorded", "Per-message history is not recorded";
    BodyExpired => GONE, "body_expired", "Message body expired";
    ContentNotRecorded => GONE, "content_not_recorded", "Message content was not recorded";
    ObjectMissing => GONE, "object_missing", "Stored message is missing";
    MessageNotFound => NOT_FOUND, "message_not_found", "Message not found";
    AttachmentsNotStored => CONFLICT, "attachments_not_stored", "Attachments were not stored";
    NotReady => SERVICE_UNAVAILABLE, "not_ready", "Not ready";
    QueryTooSlow => SERVICE_UNAVAILABLE, "query_too_slow", "Query too slow";
    Conflict => CONFLICT, "conflict", "Conflict";
    UnsupportedMediaType => UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type", "Unsupported media type";
    ServerError => INTERNAL_SERVER_ERROR, "server_error", "Internal server error";
    TenantDisabled => FORBIDDEN, "tenant_disabled", "Account disabled";
    InboundBodyGone => GONE, "inbound_body_gone", "Message body is gone";
    PasswordChangeRequired => FORBIDDEN, "password_change_required", "Password change required";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub field: Cow<'static, str>,
    pub message: Cow<'static, str>,
}

#[derive(Debug, Clone)]
pub struct ApiError {
    pub code: ErrorCode,
    pub detail: Cow<'static, str>,
    pub fields: Vec<FieldError>,
    pub extensions: Map<String, Value>,
    pub retry_after: Option<Duration>,
    pub cause: Option<Arc<dyn Error + Send + Sync>>,
}

#[derive(Serialize)]
struct Problem<'a> {
    #[serde(rename = "type")]
    problem_type: String,
    title: &'static str,
    status: u16,
    detail: &'a str,
    code: &'static str,
    request_id: &'a str,
    #[serde(skip_serializing_if = "<[FieldError]>::is_empty")]
    errors: &'a [FieldError],
    #[serde(flatten)]
    extensions: &'a Map<String, Value>,
}

impl ApiError {
    pub fn new(code: ErrorCode, detail: impl Into<Cow<'static, str>>) -> Self {
        Self {
            code,
            detail: detail.into(),
            fields: Vec::new(),
            extensions: Map::new(),
            retry_after: None,
            cause: None,
        }
    }

    pub fn unauthorized(detail: &'static str) -> Self {
        Self::new(ErrorCode::Unauthorized, detail)
    }

    pub fn forbidden(detail: impl Into<Cow<'static, str>>) -> Self {
        Self::new(ErrorCode::Forbidden, detail)
    }

    pub fn not_found(detail: impl Into<Cow<'static, str>>) -> Self {
        Self::new(ErrorCode::NotFound, detail)
    }

    pub fn conflict(detail: impl Into<Cow<'static, str>>) -> Self {
        Self::new(ErrorCode::Conflict, detail)
    }

    pub fn too_large(detail: impl Into<Cow<'static, str>>) -> Self {
        Self::new(ErrorCode::PayloadTooLarge, detail)
    }

    pub fn not_ready(detail: impl Into<Cow<'static, str>>) -> Self {
        Self::new(ErrorCode::NotReady, detail).retry_after(RETRY_WHEN_NOT_READY)
    }

    pub fn rate_limited(detail: &'static str, retry_after: Duration) -> Self {
        Self::new(ErrorCode::RateLimited, detail).retry_after(retry_after)
    }

    pub fn invalid(field: impl Into<Cow<'static, str>>, message: impl Into<Cow<'static, str>>) -> Self {
        Self::invalid_fields(vec![FieldError { field: field.into(), message: message.into() }])
    }

    pub fn invalid_fields(fields: Vec<FieldError>) -> Self {
        Self { fields, ..Self::new(ErrorCode::ValidationFailed, "One or more fields are invalid.") }
    }

    pub fn with(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.extensions.insert(name.to_owned(), value.into());
        self
    }

    pub fn reason(self, reason: &str) -> Self {
        self.with("reason", reason)
    }

    pub fn retry_after(mut self, retry_after: Duration) -> Self {
        self.retry_after = Some(retry_after);
        self
    }

    pub fn caused_by(mut self, cause: impl Error + Send + Sync + 'static) -> Self {
        self.cause = Some(Arc::new(cause));
        self
    }

    pub fn failed(cause: impl Error + Send + Sync + 'static) -> Self {
        let detail = "An internal error occurred. Quote the request_id when reporting it.";
        Self::new(ErrorCode::ServerError, detail).caused_by(cause)
    }

    pub fn of_page(error: StorageError) -> Self {
        match error.kind() {
            StorageErrorKind::InvalidInput => Self::invalid("cursor", "Not a valid cursor."),
            _ => error.into(),
        }
    }

    pub fn to_problem(&self, request_id: &str) -> Response {
        let status = self.code.status();
        let problem = Problem {
            problem_type: format!("{PROBLEM_TYPE_BASE}{}", self.code.name()),
            title: self.code.title(),
            status: status.as_u16(),
            detail: &self.detail,
            code: self.code.name(),
            request_id,
            errors: &self.fields,
            extensions: &self.extensions,
        };
        let body = serde_json::to_vec(&problem).expect("a problem holds only text, numbers and plain JSON values");
        let mut response = Response::new(Body::from(body));
        *response.status_mut() = status;
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, CONTENT_TYPE);
        if self.code == ErrorCode::Unauthorized {
            headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }

        if let Some(retry_after) = self.retry_after {
            headers.insert(header::RETRY_AFTER, whole_seconds(retry_after).into());
        }

        response
    }
}

pub fn whole_seconds(wait: Duration) -> u64 {
    (wait.as_secs() + u64::from(wait.subsec_nanos() > 0)).max(1)
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = self.code.status().into_response();
        response.extensions_mut().insert(self);
        response
    }
}

impl From<StorageError> for ApiError {
    fn from(error: StorageError) -> Self {
        match error.kind() {
            StorageErrorKind::Conflict(_) => Self::conflict("The change conflicts with existing data."),
            StorageErrorKind::Fenced => Self::not_ready(error.to_string()),
            StorageErrorKind::QueryTimeout => Self::new(
                ErrorCode::QueryTooSlow,
                "The query took too long and was stopped. Narrow it (a shorter time range, more filters) and try \
                 again.",
            )
            .caused_by(error),
            StorageErrorKind::Unavailable | StorageErrorKind::Full | StorageErrorKind::Retryable => {
                Self::not_ready("The storage backend is not available.").caused_by(error)
            }
            _ => Self::failed(error),
        }
    }
}

impl From<ServerError> for ApiError {
    fn from(error: ServerError) -> Self {
        match error.storage_error() {
            Some(storage_error) => storage_error.clone().into(),
            None => Self::failed(error),
        }
    }
}

impl From<SecretError> for ApiError {
    fn from(error: SecretError) -> Self {
        Self::failed(error)
    }
}

impl From<BodyUnavailable> for ApiError {
    fn from(unavailable: BodyUnavailable) -> Self {
        match unavailable {
            BodyUnavailable::Missing => {
                Self::new(ErrorCode::ObjectMissing, "The stored message is missing from the object storage.")
            }
            BodyUnavailable::Unreachable => {
                Self::not_ready("The object storage that holds the message cannot be reached.")
            }
        }
    }
}

impl From<SubmissionError> for ApiError {
    fn from(error: SubmissionError) -> Self {
        match error {
            SubmissionError::Failed(error) => error.into(),
            SubmissionError::Refused(refusal) => refusal.into(),
        }
    }
}

impl From<SubmissionRefusal> for ApiError {
    fn from(refusal: SubmissionRefusal) -> Self {
        match refusal {
            SubmissionRefusal::MessageTooLarge => Self::too_large("message exceeds the size limit"),
            SubmissionRefusal::Malformed(problem) => Self::invalid("$", problem),
            SubmissionRefusal::TooManyRecipients(rejection) => Self::invalid("to", rejection.message),
            SubmissionRefusal::NotAllowed(rejection) => match rejection.code {
                "tenant_disabled" => Self::new(ErrorCode::TenantDisabled, rejection.message),
                "sender_domain_not_registered"
                | "sender_domain_not_verified"
                | "sender_domain_verification_failed"
                | "sending_paused" => {
                    Self::new(ErrorCode::DomainNotVerified, rejection.message).reason(rejection.code)
                }
                "null_sender_not_allowed" | "sender_required" => Self::invalid("from", rejection.message),
                _ => Self::forbidden(rejection.message),
            },
        }
    }
}

impl From<FieldErrors> for ApiError {
    fn from(errors: FieldErrors) -> Self {
        Self::invalid_fields(errors.0)
    }
}

#[derive(Debug, Default)]
pub struct FieldErrors(Vec<FieldError>);

impl FieldErrors {
    pub fn add(&mut self, field: impl Into<Cow<'static, str>>, message: impl Into<Cow<'static, str>>) {
        self.0.push(FieldError { field: field.into(), message: message.into() });
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn check(self) -> Result<(), ApiError> {
        if self.0.is_empty() { Ok(()) } else { Err(self.into()) }
    }

    pub fn check_so_far(&mut self) -> Result<(), ApiError> {
        std::mem::take(self).check()
    }
}
