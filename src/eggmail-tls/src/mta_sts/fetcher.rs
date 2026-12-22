use std::sync::Arc;
use std::time::Duration;

use eggmail_core::host_names;
use eggmail_core::https::{HttpsClient, HttpsError, HttpsMethod, HttpsRequest, HttpsResponse, HttpsUrl, ResponseBody};
use tokio::time;

use super::policy::{MAX_POLICY_BYTES, MtaStsPolicy};
use crate::failure::TlsFailure;

const USER_AGENT: &str = "EggMail-MTA-STS/1.0";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtaStsFetchFailure {
    InvalidDomain,
    Connection,
    InvalidCertificate,
    Timeout,
    HttpStatus,
    Redirected,
    ContentType,
    TooLarge,
    InvalidPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtaStsFetchError {
    pub failure: MtaStsFetchFailure,
    pub detail: String,
}

impl MtaStsFetchError {
    fn new(failure: MtaStsFetchFailure, detail: impl Into<String>) -> Self {
        Self { failure, detail: detail.into() }
    }

    pub fn tls_failure(&self) -> TlsFailure {
        match self.failure {
            MtaStsFetchFailure::InvalidCertificate => TlsFailure::StsWebpkiInvalid,
            MtaStsFetchFailure::InvalidPolicy => TlsFailure::StsPolicyInvalid,
            _ => TlsFailure::StsPolicyFetchError,
        }
    }
}

impl From<HttpsError> for MtaStsFetchError {
    fn from(error: HttpsError) -> Self {
        let failure = match error {
            HttpsError::InvalidCertificate => MtaStsFetchFailure::InvalidCertificate,
            _ => MtaStsFetchFailure::Connection,
        };
        Self::new(failure, error.to_string())
    }
}

#[derive(Clone)]
pub struct MtaStsFetcher {
    https: Arc<dyn HttpsClient>,
    timeout: Duration,
}

impl MtaStsFetcher {
    pub fn new(https: Arc<dyn HttpsClient>) -> Self {
        Self { https, timeout: DEFAULT_TIMEOUT }
    }

    pub fn with_timeout(self, timeout: Duration) -> Self {
        Self { timeout, ..self }
    }

    pub async fn fetch(&self, domain: &str) -> Result<MtaStsPolicy, MtaStsFetchError> {
        let url = host_names::normalize(domain)
            .and_then(|domain| HttpsUrl::new(&format!("mta-sts.{domain}"), "/.well-known/mta-sts.txt"))
            .ok_or_else(|| MtaStsFetchError::new(MtaStsFetchFailure::InvalidDomain, "invalid policy domain"))?;
        let request = HttpsRequest {
            method: HttpsMethod::Get,
            url: &url,
            headers: &[("User-Agent", USER_AGENT), ("Accept", "text/plain")],
            body: &[],
            max_response_bytes: MAX_POLICY_BYTES,
        };
        let response = time::timeout(self.timeout, self.https.send(request))
            .await
            .map_err(|_| MtaStsFetchError::new(MtaStsFetchFailure::Timeout, "fetch timed out"))??;
        policy_in(response)
    }
}

fn policy_in(response: HttpsResponse) -> Result<MtaStsPolicy, MtaStsFetchError> {
    let fail = |failure, detail: String| Err(MtaStsFetchError::new(failure, detail));
    match response.status {
        200 => {}
        status @ 300..=399 => {
            return fail(MtaStsFetchFailure::Redirected, format!("redirect (HTTP {status}) is not allowed"));
        }
        status => return fail(MtaStsFetchFailure::HttpStatus, format!("HTTP {status}")),
    }

    if !response.content_type.as_deref().is_some_and(is_utf8_text) {
        return fail(MtaStsFetchFailure::ContentType, "content type is not text/plain in UTF-8".to_owned());
    }

    match response.body {
        ResponseBody::TooLarge => fail(MtaStsFetchFailure::TooLarge, "body exceeds size limit".to_owned()),
        ResponseBody::Complete(body) => MtaStsPolicy::parse(&body)
            .map_err(|invalid| MtaStsFetchError::new(MtaStsFetchFailure::InvalidPolicy, invalid.to_string())),
    }
}

fn is_utf8_text(content_type: &str) -> bool {
    let mut parts = content_type.split(';').map(str::trim);
    let is_text = parts.next().is_some_and(|media_type| media_type.eq_ignore_ascii_case("text/plain"));
    let mut charsets = parts.filter_map(|parameter| {
        let (name, value) = parameter.split_once('=')?;
        name.trim().eq_ignore_ascii_case("charset").then(|| value.trim().trim_matches('"'))
    });
    is_text
        && charsets
            .all(|charset| charset.eq_ignore_ascii_case("utf-8") || charset.eq_ignore_ascii_case("us-ascii"))
}
