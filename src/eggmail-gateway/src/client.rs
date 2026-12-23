use std::fmt;
use std::time::Duration;

use eggmail_http_client::{
    Bytes, HeaderMap, HeaderValue, HttpClient, HttpError, HttpRequest, HttpResponse, Method, Reach, StatusCode, Url,
    header,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use uuid::Uuid;

use crate::held_mail::HeldMail;
use crate::links::{HandlingReport, HeldAddresses, LinkDetails, LinkRequest, LinkRequested, WantedAddresses};

const LINK_REQUESTS: &str = "/api/v1/gateway/link-requests";
const LINK: &str = "/api/v1/gateway/link";
const ADDRESSES: &str = "/api/v1/gateway/link/addresses";
const MAIL: &str = "/api/v1/gateway/mail";
const JSON: HeaderValue = HeaderValue::from_static("application/json");
const TIME_FOR_AN_ANSWER: Duration = Duration::from_secs(30);
const TIME_FOR_A_MESSAGE: Duration = Duration::from_mins(5);
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub enum GatewayError {
    InvalidServer,
    InvalidSecret,
    Unreachable(HttpError),
    TooSlow,
    SecretRefused,
    NoGatewayThere,
    Refused(String),
    NotUnderstood,
}

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidServer => {
                f.write_str("The gateway must be an https address, such as https://mail.example.com.")
            }
            Self::InvalidSecret => f.write_str("The secret of the link is damaged."),
            Self::Unreachable(error) => write!(f, "The gateway cannot be reached: {error}."),
            Self::TooSlow => f.write_str("The gateway did not answer in time."),
            Self::SecretRefused => f.write_str("The gateway does not know this server: the link was ended there."),
            Self::NoGatewayThere => {
                f.write_str("There is no gateway for other mail servers at this address, or it is switched off there.")
            }
            Self::Refused(reason) => write!(f, "The gateway refused: {reason}"),
            Self::NotUnderstood => f.write_str("The answer of the gateway cannot be understood."),
        }
    }
}

impl std::error::Error for GatewayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unreachable(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkState {
    Waiting,
    Linked(LinkDetails),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandedOver {
    pub mail: HeldMail,
    pub is_complete: bool,
}

#[derive(Deserialize)]
struct Problem {
    detail: String,
}

pub struct GatewayClient {
    http: HttpClient,
    server: Url,
    authorization: HeaderValue,
}

impl GatewayClient {
    pub fn new(http: HttpClient, server: &str, secret: &str) -> Result<Self, GatewayError> {
        let server = Url::parse(server.trim()).ok();
        let server = server.filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
        let server = server.ok_or(GatewayError::InvalidServer)?;
        let mut authorization =
            HeaderValue::try_from(format!("Bearer {secret}")).map_err(|_| GatewayError::InvalidSecret)?;
        authorization.set_sensitive(true);
        Ok(Self { http, server, authorization })
    }

    pub async fn request_link(&self, request: &LinkRequest) -> Result<LinkRequested, GatewayError> {
        let answer = self.exchange(Method::POST, LINK_REQUESTS, to_json(request)).await?;
        answer.accepted()?.read()
    }

    pub async fn link(&self) -> Result<LinkState, GatewayError> {
        let answer = self.exchange(Method::GET, LINK, Bytes::new()).await?.accepted()?;
        if answer.status == StatusCode::ACCEPTED {
            return Ok(LinkState::Waiting);
        }

        answer.read().map(LinkState::Linked)
    }

    pub async fn unlink(&self) -> Result<(), GatewayError> {
        self.exchange(Method::DELETE, LINK, Bytes::new()).await?.accepted().map(drop)
    }

    pub async fn set_addresses(&self, addresses: Vec<String>) -> Result<HeldAddresses, GatewayError> {
        let answer = self.exchange(Method::PUT, ADDRESSES, to_json(&WantedAddresses { addresses })).await?;
        answer.accepted()?.read()
    }

    pub async fn next_mail(&self, wait: Duration, max_bytes: usize) -> Result<Option<HandedOver>, GatewayError> {
        let path = format!("{MAIL}?wait={}", wait.as_secs());
        let response = within(wait + TIME_FOR_AN_ANSWER, self.send(Method::GET, &path, Bytes::new())).await?;
        if response.status != StatusCode::OK {
            let answer = within(TIME_FOR_AN_ANSWER, Answer::read_from(response)).await?;
            return answer.accepted().map(|_| None);
        }

        let content = within(TIME_FOR_A_MESSAGE, response.body.read(max_bytes)).await?;
        let mail = HeldMail::parse(&content.bytes.into()).ok_or(GatewayError::NotUnderstood)?;
        Ok(Some(HandedOver { mail, is_complete: content.is_complete }))
    }

    pub async fn report(&self, message_id: Uuid, report: &HandlingReport) -> Result<bool, GatewayError> {
        let path = format!("{MAIL}/{}/outcome", message_id.simple());
        let answer = self.exchange(Method::POST, &path, to_json(report)).await?;
        if matches!(answer.status, StatusCode::NOT_FOUND | StatusCode::CONFLICT) {
            return Ok(false);
        }

        answer.accepted().map(|_| true)
    }

    async fn exchange(&self, method: Method, path: &str, body: Bytes) -> Result<Answer, GatewayError> {
        within(TIME_FOR_AN_ANSWER, async { Answer::read_from(self.send(method, path, body).await?).await }).await
    }

    async fn send(&self, method: Method, path: &str, body: Bytes) -> Result<HttpResponse, HttpError> {
        let url = self.server.join(path).expect("the paths of a gateway are valid");
        let mut headers = HeaderMap::from_iter([(header::AUTHORIZATION, self.authorization.clone())]);
        if !body.is_empty() {
            headers.insert(header::CONTENT_TYPE, JSON);
        }

        self.http.send(HttpRequest { method, url: &url, headers, body, reach: Reach::Anywhere }).await
    }
}

struct Answer {
    status: StatusCode,
    body: Vec<u8>,
}

impl Answer {
    async fn read_from(response: HttpResponse) -> Result<Self, HttpError> {
        let status = response.status;
        Ok(Self { status, body: response.body.read(MAX_ANSWER_BYTES).await?.bytes })
    }

    fn accepted(self) -> Result<Self, GatewayError> {
        match self.status {
            status if status.is_success() => Ok(self),
            StatusCode::UNAUTHORIZED => Err(GatewayError::SecretRefused),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Err(GatewayError::NoGatewayThere),
            status => {
                let problem: Option<Problem> = serde_json::from_slice(&self.body).ok();
                let reason = problem.map(|problem| problem.detail);
                Err(GatewayError::Refused(reason.unwrap_or_else(|| format!("it answered {}.", status.as_u16()))))
            }
        }
    }

    fn read<T: DeserializeOwned>(&self) -> Result<T, GatewayError> {
        serde_json::from_slice(&self.body).map_err(|_| GatewayError::NotUnderstood)
    }
}

async fn within<T>(
    longest: Duration,
    exchange: impl Future<Output = Result<T, HttpError>>,
) -> Result<T, GatewayError> {
    timeout(longest, exchange).await.map_err(|_| GatewayError::TooSlow)?.map_err(GatewayError::Unreachable)
}

fn to_json(value: &impl Serialize) -> Bytes {
    serde_json::to_vec(value).expect("questions to a gateway hold only text").into()
}
