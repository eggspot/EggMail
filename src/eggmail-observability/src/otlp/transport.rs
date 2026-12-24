use std::error::Error;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use eggmail_http_client::{
    Bytes, HeaderMap, HeaderName, HeaderValue, HttpClient, HttpClientOptions, HttpError, HttpRequest, Method, Reach,
    StatusCode, Url, header,
};
use opentelemetry_proto::tonic::collector::logs::v1::logs_service_client::LogsServiceClient;
use opentelemetry_proto::tonic::collector::metrics::v1::metrics_service_client::MetricsServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use prost::Message;
use rustls::RootCertStore;
use tonic::metadata::{Ascii, MetadataKey, MetadataMap, MetadataValue};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Extensions, Request, Status};

use super::messages::Export;
use super::options::{OtlpOptions, OtlpTransport};
use crate::console_log::with_causes;

const PROTOBUF: HeaderValue = HeaderValue::from_static("application/x-protobuf");
const MAX_ANSWER_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub enum OtlpSetupError {
    InvalidEndpoint(Box<dyn Error + Send + Sync>),
    InvalidHeader(String),
}

impl fmt::Display for OtlpSetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEndpoint(error) => write!(f, "the OTLP endpoint cannot be used: {error}"),
            Self::InvalidHeader(name) => write!(f, "the OTLP header '{name}' has a name or value that cannot be sent"),
        }
    }
}

impl Error for OtlpSetupError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidEndpoint(error) => Some(error.as_ref()),
            Self::InvalidHeader(_) => None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct ExportError {
    pub(crate) is_temporary: bool,
    pub(crate) retry_after: Option<Duration>,
    reason: String,
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl Error for ExportError {}

impl From<Status> for ExportError {
    fn from(status: Status) -> Self {
        let is_temporary = matches!(
            status.code(),
            Code::Cancelled
                | Code::DeadlineExceeded
                | Code::ResourceExhausted
                | Code::Aborted
                | Code::OutOfRange
                | Code::Unavailable
                | Code::DataLoss
        );
        let reason = format!("{:?}: {}", status.code(), status.message());
        Self { is_temporary, retry_after: None, reason }
    }
}

impl From<HttpError> for ExportError {
    fn from(error: HttpError) -> Self {
        Self { is_temporary: true, retry_after: None, reason: with_causes(&error) }
    }
}

#[derive(Clone)]
pub(crate) enum Transport {
    Grpc { channel: Channel, metadata: MetadataMap },
    Http { client: HttpClient, endpoint: Url, headers: HeaderMap, timeout: Duration },
}

impl Transport {
    pub(crate) fn new(options: &OtlpOptions, roots: &RootCertStore) -> Result<Self, OtlpSetupError> {
        match options.transport {
            OtlpTransport::Grpc => Self::grpc(options, roots),
            OtlpTransport::HttpProtobuf => Self::http(options, roots),
        }
    }

    fn grpc(options: &OtlpOptions, roots: &RootCertStore) -> Result<Self, OtlpSetupError> {
        let mut metadata = MetadataMap::new();
        for (name, value) in &options.headers {
            let (key, value) = pair::<MetadataKey<Ascii>, MetadataValue<Ascii>>(name, value)?;
            metadata.insert(key, value);
        }

        let channel = channel_to(options, roots).map_err(|error| OtlpSetupError::InvalidEndpoint(error.into()))?;
        Ok(Self::Grpc { channel, metadata })
    }

    fn http(options: &OtlpOptions, roots: &RootCertStore) -> Result<Self, OtlpSetupError> {
        let mut headers = HeaderMap::new();
        for (name, value) in &options.headers {
            let (name, value) = pair::<HeaderName, HeaderValue>(name, value)?;
            headers.insert(name, value);
        }

        headers.insert(header::CONTENT_TYPE, PROTOBUF);
        let client = HttpClient::start(roots.clone(), HttpClientOptions::default())
            .map_err(|error| OtlpSetupError::InvalidEndpoint(error.into()))?;
        Ok(Self::Http { client, endpoint: options.endpoint.clone(), headers, timeout: options.request_timeout })
    }

    pub(crate) async fn send(&self, export: Export) -> Result<(), ExportError> {
        match self {
            Self::Grpc { channel, metadata } => call(channel.clone(), metadata.clone(), export).await,
            Self::Http { client, endpoint, headers, timeout } => {
                let posted = post(client, endpoint, headers.clone(), export);
                tokio::time::timeout(*timeout, posted).await.unwrap_or_else(|_| {
                    let reason = format!("no answer within {timeout:?}");
                    Err(ExportError { is_temporary: true, retry_after: None, reason })
                })
            }
        }
    }
}

fn pair<K: FromStr, V: FromStr>(name: &str, value: &str) -> Result<(K, V), OtlpSetupError> {
    match (name.to_ascii_lowercase().parse(), value.parse()) {
        (Ok(key), Ok(value)) => Ok((key, value)),
        _ => Err(OtlpSetupError::InvalidHeader(name.to_owned())),
    }
}

fn channel_to(options: &OtlpOptions, roots: &RootCertStore) -> Result<Channel, tonic::transport::Error> {
    let mut endpoint = Endpoint::from_shared(options.endpoint.to_string())?
        .user_agent(format!("{}/{}", options.service_name, options.service_version))?
        .connect_timeout(options.request_timeout)
        .timeout(options.request_timeout);
    if options.endpoint.scheme() == "https" {
        endpoint = endpoint.tls_config(ClientTlsConfig::new().trust_anchors(roots.roots.iter().cloned()))?;
    }

    Ok(endpoint.connect_lazy())
}

async fn call(channel: Channel, metadata: MetadataMap, export: Export) -> Result<(), ExportError> {
    match export {
        Export::Traces(traces) => {
            TraceServiceClient::new(channel).export(with_metadata(traces, metadata)).await?;
        }
        Export::Logs(logs) => {
            LogsServiceClient::new(channel).export(with_metadata(logs, metadata)).await?;
        }
        Export::Metrics(metrics) => {
            MetricsServiceClient::new(channel).export(with_metadata(metrics, metadata)).await?;
        }
    }

    Ok(())
}

fn with_metadata<T>(message: T, metadata: MetadataMap) -> Request<T> {
    Request::from_parts(metadata, Extensions::default(), message)
}

async fn post(client: &HttpClient, endpoint: &Url, headers: HeaderMap, export: Export) -> Result<(), ExportError> {
    let (path, body) = match export {
        Export::Traces(traces) => ("traces", traces.encode_to_vec()),
        Export::Logs(logs) => ("logs", logs.encode_to_vec()),
        Export::Metrics(metrics) => ("metrics", metrics.encode_to_vec()),
    };
    let mut url = endpoint.clone();
    url.set_path(&format!("{}/v1/{path}", endpoint.path().trim_end_matches('/')));
    let body = Bytes::from(body);
    let request = HttpRequest { method: Method::POST, url: &url, headers, body, reach: Reach::Anywhere };
    let response = client.send(request).await?;
    let status = response.status;
    let retry_after = response.header("retry-after").and_then(|seconds| seconds.parse().ok()).map(Duration::from_secs);
    if status.is_success() {
        response.body.read(MAX_ANSWER_BYTES).await?;
        return Ok(());
    }

    let is_temporary = matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    );
    Err(ExportError { is_temporary, retry_after, reason: format!("HTTP status {status}") })
}
