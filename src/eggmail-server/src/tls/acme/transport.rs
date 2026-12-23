use std::error::Error;
use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use eggmail_http_client::header::{HeaderValue, RETRY_AFTER, USER_AGENT};
use eggmail_http_client::{Bytes, HttpClient, HttpError, HttpRequest, HttpResponse, Method, Reach, StatusCode, Url};
use http_body_util::{BodyExt as _, Collected};
use instant_acme::{BodyWrapper, BytesResponse, Problem};
use serde_json::Value;

use super::error::AcmeError;

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const CLIENT_NAME: &str = "EggMail-ACME/1.0";

#[derive(Clone)]
pub(super) struct AuthorityTransport {
    http: HttpClient,
    timeout: Duration,
    last_wait: Arc<Mutex<Option<Duration>>>,
}

#[derive(Debug)]
enum TransportError {
    Unusable(String),
    Unreachable(HttpError),
    TimedOut,
    TooLarge,
    Refused(StatusCode),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unusable(reason) => write!(f, "The request to the ACME server cannot be made: {reason}"),
            Self::Unreachable(error) => {
                write!(f, "The ACME server could not be reached or answered unexpectedly: {error}")
            }
            Self::TimedOut => f.write_str("The ACME server did not answer in time."),
            Self::TooLarge => {
                f.write_str("The ACME server sent an answer this client cannot read (it is larger than 1 MiB).")
            }
            Self::Refused(status) => write!(f, "ACME server error: HTTP status {status}"),
        }
    }
}

impl Error for TransportError {}

impl TransportError {
    fn is_temporary(&self) -> bool {
        match self {
            Self::Unusable(_) => false,
            Self::Unreachable(_) | Self::TimedOut | Self::TooLarge => true,
            Self::Refused(status) => status.is_server_error() || *status == StatusCode::TOO_MANY_REQUESTS,
        }
    }
}

impl AuthorityTransport {
    pub(super) fn new(http: HttpClient, timeout: Duration) -> Self {
        Self { http, timeout, last_wait: Arc::default() }
    }

    pub(super) fn last_wait(&self) -> Option<Duration> {
        *self.last_wait.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) async fn get(&self, url: &str) -> Result<Bytes, AcmeError> {
        let request = http::Request::builder().uri(url).body(BodyWrapper::default());
        let request = request.map_err(|error| AcmeError::new(format!("The CA's URL is not usable: {error}")))?;
        let answer = self.exchange(request).await;
        let (_, body) = answer.map_err(|error| self.of_transport(&error))?;
        Ok(body)
    }

    pub(super) fn explain(&self, error: instant_acme::Error) -> AcmeError {
        match error {
            instant_acme::Error::Api(problem) => AcmeError::of_problem(&problem).after(self.last_wait()),
            instant_acme::Error::Json(error) => {
                AcmeError::temporary(format!("The ACME server sent an answer this client cannot read ({error})."))
            }
            instant_acme::Error::Other(cause) => match cause.downcast::<TransportError>() {
                Ok(error) => self.of_transport(&error),
                Err(other) => AcmeError::new(format!("ACME error: {other}")),
            },
            other => AcmeError::new(format!("ACME error: {other}")),
        }
    }

    fn of_transport(&self, error: &TransportError) -> AcmeError {
        let refusal_wait = if matches!(error, TransportError::Refused(_)) { self.last_wait() } else { None };
        let explained = if error.is_temporary() {
            AcmeError::temporary(error.to_string())
        } else {
            AcmeError::new(error.to_string())
        };
        explained.after(refusal_wait)
    }

    async fn exchange(
        &self,
        request: http::Request<BodyWrapper<Bytes>>,
    ) -> Result<(http::response::Parts, Bytes), TransportError> {
        let (mut head, body) = request.into_parts();
        head.headers.insert(USER_AGENT, HeaderValue::from_static(CLIENT_NAME));
        let url = Url::parse(&head.uri.to_string()).map_err(|error| TransportError::Unusable(error.to_string()))?;
        let Ok(body) = body.collect().await.map(Collected::to_bytes);
        let is_read = head.method != Method::POST;
        let request =
            HttpRequest { method: head.method, url: &url, headers: head.headers, body, reach: Reach::Anywhere };
        let exchange = async {
            let response = self.http.send(request).await?;
            let (status, headers) = (response.status, response.headers.clone());
            let wait = wait_asked_by(&response);
            Ok::<_, HttpError>((status, headers, wait, response.body.read(MAX_RESPONSE_BYTES).await?))
        };
        let (status, headers, wait, content) = tokio::time::timeout(self.timeout, exchange)
            .await
            .map_err(|_| TransportError::TimedOut)?
            .map_err(TransportError::Unreachable)?;
        *self.last_wait.lock().unwrap_or_else(PoisonError::into_inner) = wait;
        if !content.is_complete {
            return Err(TransportError::TooLarge);
        }

        if status.as_u16() >= 400 && (is_read || !is_problem(&content.bytes)) {
            return Err(TransportError::Refused(status));
        }

        let mut answer = http::Response::new(());
        *answer.status_mut() = status;
        *answer.headers_mut() = headers;
        Ok((answer.into_parts().0, content.bytes.into()))
    }
}

impl instant_acme::HttpClient for AuthorityTransport {
    fn request(
        &self,
        request: http::Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Result<BytesResponse, instant_acme::Error>> + Send>> {
        let transport = self.clone();
        Box::pin(async move {
            let answer = transport.exchange(request).await;
            let (parts, body) = answer.map_err(|error| instant_acme::Error::Other(Box::new(error)))?;
            Ok(BytesResponse { parts, body: Box::new(body) })
        })
    }
}

pub(super) fn is_transport_failure(cause: &(dyn Error + Send + Sync + 'static)) -> bool {
    cause.is::<TransportError>()
}

fn is_problem(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body).is_ok_and(|body| body.is_object())
        && serde_json::from_slice::<Problem>(body).is_ok()
}

pub(super) fn wait_asked_by(response: &HttpResponse) -> Option<Duration> {
    let text = response.header(RETRY_AFTER.as_str())?.trim();
    match text.parse() {
        Ok(seconds) => Some(Duration::from_secs(seconds)),
        Err(_) => {
            let date = httpdate::parse_http_date(text).ok()?;
            Some(date.duration_since(SystemTime::now()).unwrap_or_default())
        }
    }
}
