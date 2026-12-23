use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use eggmail_core::Clock;
use eggmail_http_client::{
    HeaderMap, HeaderValue, HttpClient, HttpError, HttpRequest, HttpResponse, Method, Reach, StatusCode, Url, header,
};
use time::OffsetDateTime;

use crate::error::ObjectStorageError;
use crate::listing;
use crate::metrics::{REQUEST_DURATION, REQUESTS};
use crate::signing::RequestSigner;

const MAX_ANSWER_BYTES: usize = 4 * 1024 * 1024;
const PAUSES_BETWEEN_TRIES: [Duration; 2] = [Duration::from_millis(100), Duration::from_millis(400)];

#[derive(Debug, Clone)]
pub struct BucketOptions {
    pub endpoint: Url,
    pub name: String,
    pub has_name_in_path: bool,
    pub request_timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectSummary {
    pub key: String,
    pub modified_at: OffsetDateTime,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectPage {
    pub objects: Vec<ObjectSummary>,
    pub next: Option<String>,
}

pub struct Bucket {
    http: HttpClient,
    signer: RequestSigner,
    clock: Arc<dyn Clock>,
    base: Url,
    request_timeout: Duration,
}

impl Bucket {
    pub fn new(
        http: HttpClient,
        signer: RequestSigner,
        clock: Arc<dyn Clock>,
        options: &BucketOptions,
    ) -> Result<Self, ObjectStorageError> {
        Ok(Self { http, signer, clock, base: base_of(options)?, request_timeout: options.request_timeout })
    }

    pub async fn put(&self, key: &str, content: Bytes) -> Result<(), ObjectStorageError> {
        self.measured("put", self.call(Method::PUT, self.url_of(key), content)).await.map(drop)
    }

    pub async fn get(&self, key: &str, max_bytes: usize) -> Result<Option<Bytes>, ObjectStorageError> {
        let work = async {
            let Some(response) = self.call(Method::GET, self.url_of(key), Bytes::new()).await? else {
                return Ok(None);
            };
            let read = tokio::time::timeout(self.request_timeout, response.body.read(max_bytes));
            let content = read.await.map_err(|_| ObjectStorageError::TimedOut)?;
            let content = content.map_err(ObjectStorageError::Unreachable)?;
            if !content.is_complete {
                return Err(ObjectStorageError::TooLarge { max_bytes });
            }

            Ok(Some(Bytes::from(content.bytes)))
        };
        self.measured("get", work).await
    }

    pub async fn delete(&self, key: &str) -> Result<(), ObjectStorageError> {
        self.measured("delete", self.call(Method::DELETE, self.url_of(key), Bytes::new())).await.map(drop)
    }

    pub async fn list(&self, prefix: &str, next: Option<&str>) -> Result<ObjectPage, ObjectStorageError> {
        let mut url = self.base.clone();
        let continuation = next.map(|token| format!("continuation-token={}&", encoded(token))).unwrap_or_default();
        url.set_query(Some(&format!("{continuation}list-type=2&prefix={}", encoded(prefix))));
        let work = async {
            let response = self.call(Method::GET, url, Bytes::new()).await?;
            let response = response.ok_or(ObjectStorageError::Refused {
                status: StatusCode::NOT_FOUND,
                code: Some("NoSuchBucket".to_owned()),
            })?;
            let read = tokio::time::timeout(self.request_timeout, response.body.read(MAX_ANSWER_BYTES));
            let content = read.await.map_err(|_| ObjectStorageError::TimedOut)?;
            let content = content.map_err(ObjectStorageError::Unreachable)?;
            listing::read_page(&content.bytes).map(Some).ok_or(ObjectStorageError::UnreadableAnswer)
        };
        let page = self.measured("list", work).await?;
        page.ok_or(ObjectStorageError::UnreadableAnswer)
    }

    fn url_of(&self, key: &str) -> Url {
        let mut url = self.base.clone();
        let start = self.base.path().trim_end_matches('/');
        let segments: Vec<_> = key.split('/').map(encoded).collect();
        url.set_path(&format!("{start}/{}", segments.join("/")));
        url
    }

    async fn call(
        &self,
        method: Method,
        url: Url,
        content: Bytes,
    ) -> Result<Option<HttpResponse>, ObjectStorageError> {
        for pause in PAUSES_BETWEEN_TRIES {
            match self.call_once(&method, &url, &content).await {
                Err(error) if error.is_temporary() => tokio::time::sleep(pause).await,
                answer => return answer,
            }
        }

        self.call_once(&method, &url, &content).await
    }

    async fn call_once(
        &self,
        method: &Method,
        url: &Url,
        content: &Bytes,
    ) -> Result<Option<HttpResponse>, ObjectStorageError> {
        let mut headers = HeaderMap::new();
        if *method == Method::PUT {
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
        }

        self.signer.sign(method, url, &mut headers, content, self.clock.now());
        let request =
            HttpRequest { method: method.clone(), url, headers, body: content.clone(), reach: Reach::Anywhere };
        let sent = tokio::time::timeout(self.request_timeout, self.http.send(request)).await;
        let response = sent.map_err(|_| ObjectStorageError::TimedOut)?.map_err(failure_of)?;
        let status = response.status;
        if status.is_success() {
            return Ok(Some(response));
        }

        if status.is_server_error() || matches!(status, StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT) {
            return Err(ObjectStorageError::Busy(status));
        }

        let read = tokio::time::timeout(self.request_timeout, response.body.read(MAX_ANSWER_BYTES)).await;
        let code = read.ok().and_then(Result::ok).and_then(|content| listing::error_code(&content.bytes));
        let is_missing_object = status == StatusCode::NOT_FOUND && code.as_deref() != Some("NoSuchBucket");
        if is_missing_object { Ok(None) } else { Err(ObjectStorageError::Refused { status, code }) }
    }

    async fn measured<T>(
        &self,
        operation: &'static str,
        work: impl Future<Output = Result<Option<T>, ObjectStorageError>>,
    ) -> Result<Option<T>, ObjectStorageError> {
        let started = Instant::now();
        let result = work.await;
        let outcome = match &result {
            Ok(Some(_)) => "done",
            Ok(None) => "missing",
            Err(error) if error.is_temporary() => "unavailable",
            Err(_) => "refused",
        };
        REQUESTS.add_for(&[operation, outcome], 1);
        REQUEST_DURATION.record_for(&[operation], started.elapsed().as_secs_f64());
        result
    }
}

fn base_of(options: &BucketOptions) -> Result<Url, ObjectStorageError> {
    let invalid = || {
        ObjectStorageError::InvalidAddress(format!(
            "'{}' with the bucket '{}' is not an address of an object storage",
            options.endpoint, options.name
        ))
    };
    let mut base = options.endpoint.clone();
    let start = base.path().trim_end_matches('/').to_owned();
    if options.has_name_in_path {
        base.set_path(&format!("{start}/{}", encoded(&options.name)));
    } else {
        let host = format!("{}.{}", options.name, base.host_str().ok_or_else(invalid)?);
        base.set_host(Some(&host)).map_err(|_| invalid())?;
        base.set_path(&format!("{start}/"));
    }

    Ok(base)
}

fn failure_of(error: HttpError) -> ObjectStorageError {
    if error.is_timeout() { ObjectStorageError::TimedOut } else { ObjectStorageError::Unreachable(error) }
}

fn encoded(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }

    encoded
}
