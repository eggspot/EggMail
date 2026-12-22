use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::https::{HttpsClient, HttpsError, HttpsMethod, HttpsRequest, HttpsUrl};
use tokio::time;

use super::report::GZIP_MEDIA_TYPE;

const USER_AGENT: &str = "EggMail-TLS-RPT/1.0";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REPORT_BYTES: usize = 10 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportSendError {
    ReportTooLarge,
    TimedOut,
    Redirected(u16),
    Refused(u16),
    Https(HttpsError),
}

impl fmt::Display for ReportSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReportTooLarge => f.write_str("the report exceeds the size limit"),
            Self::TimedOut => f.write_str("the request timed out"),
            Self::Redirected(status) => write!(f, "HTTP {status}: redirects are not followed"),
            Self::Refused(status) => write!(f, "HTTP {status}"),
            Self::Https(error) => error.fmt(f),
        }
    }
}

impl Error for ReportSendError {}

#[derive(Clone)]
pub struct HttpsReportSender {
    https: Arc<dyn HttpsClient>,
    timeout: Duration,
}

impl HttpsReportSender {
    pub fn new(https: Arc<dyn HttpsClient>) -> Self {
        Self { https, timeout: DEFAULT_TIMEOUT }
    }

    pub fn with_timeout(self, timeout: Duration) -> Self {
        Self { timeout, ..self }
    }

    pub async fn send(&self, url: &HttpsUrl, compressed_report: &[u8]) -> Result<(), ReportSendError> {
        if compressed_report.len() > MAX_REPORT_BYTES {
            return Err(ReportSendError::ReportTooLarge);
        }

        let request = HttpsRequest {
            method: HttpsMethod::Post,
            url,
            headers: &[("User-Agent", USER_AGENT), ("Content-Type", GZIP_MEDIA_TYPE)],
            body: compressed_report,
            max_response_bytes: MAX_RESPONSE_BYTES,
        };
        let response = time::timeout(self.timeout, self.https.send(request))
            .await
            .map_err(|_| ReportSendError::TimedOut)?
            .map_err(ReportSendError::Https)?;
        match response.status {
            200..=299 => Ok(()),
            status @ 300..=399 => Err(ReportSendError::Redirected(status)),
            status => Err(ReportSendError::Refused(status)),
        }
    }
}
