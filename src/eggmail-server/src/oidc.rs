pub mod attempt;
pub mod companies;
mod id_token;
mod provider;

use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_http_client::{HeaderMap, HeaderValue, HttpClient, HttpRequest, Method, Reach, Url, header};
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::timeout;
use url::form_urlencoded::{self, byte_serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use self::attempt::SignInAttempt;
pub use self::id_token::SignedInPerson;
use self::id_token::{Expected, TokenProblem};
use self::provider::{ClientAuthentication, Provider};
use crate::error::{Result, ServerError};
use crate::settings::Settings;

pub const CALLBACK_PATH: &str = "/api/v1/session/oidc/callback";
const PROVIDER_KEPT_FOR: Duration = Duration::from_hours(1);
const BETWEEN_KEY_REFRESHES: Duration = Duration::from_mins(1);
const PAUSE_AFTER_FAILURE: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OidcError {
    Unavailable(String),
    Refused(String),
}

impl fmt::Display for OidcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(problem) => write!(f, "the sign-in service is not usable: {problem}"),
            Self::Refused(problem) => write!(f, "the sign-in was refused: {problem}"),
        }
    }
}

impl Error for OidcError {}

#[derive(Default)]
struct Known {
    provider: Option<Arc<Provider>>,
    checked_at: Option<Duration>,
}

impl Known {
    fn age_at(&self, now: Duration) -> Option<Duration> {
        self.checked_at.map(|checked_at| now.saturating_sub(checked_at))
    }
}

pub struct CompanyProvider {
    pub tenant_id: Uuid,
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<Zeroizing<String>>,
    pub origin: String,
    pub reach: Reach,
}

pub fn provider_name_of(tenant_id: Uuid) -> String {
    format!("company-{}", tenant_id.simple())
}

pub struct OidcClient {
    http: HttpClient,
    reach: Reach,
    clock: Arc<dyn Clock>,
    issuer: String,
    client_id: String,
    client_secret: Option<Zeroizing<String>>,
    callback_url: String,
    provider_name: String,
    display_name: String,
    known: Mutex<Known>,
}

#[derive(Deserialize)]
struct TokenAnswer {
    id_token: Option<String>,
}

#[derive(Deserialize)]
pub struct TokenRefusal {
    error: String,
}

impl TokenRefusal {
    pub fn reason_in(answer: &[u8]) -> String {
        let refusal = serde_json::from_slice::<Self>(answer).map(|refusal| refusal.error);
        printable(refusal.as_deref().unwrap_or("no reason given"))
    }
}

impl OidcClient {
    pub fn of_settings(settings: &Settings, http: HttpClient, clock: Arc<dyn Clock>) -> Result<Option<Self>> {
        let oidc = &settings.oidc;
        let (Some(issuer), Some(client_id), Some(origin)) =
            (&oidc.issuer, &oidc.client_id, settings.dashboard.public_origin())
        else {
            return Ok(None);
        };
        let client_secret = oidc.client_secret.load().map_err(ServerError::new)?;
        if client_secret.as_ref().is_some_and(|secret| secret.is_empty()) {
            return Err(ServerError::new("The secret of Oidc:ClientSecret or its file is empty."));
        }

        Ok(Some(Self {
            http,
            reach: Reach::Anywhere,
            clock,
            issuer: issuer.trim().to_owned(),
            client_id: client_id.trim().to_owned(),
            client_secret,
            callback_url: format!("{origin}{CALLBACK_PATH}"),
            provider_name: oidc.provider.clone(),
            display_name: oidc.display_name.clone(),
            known: Mutex::default(),
        }))
    }

    pub fn of_company(company: CompanyProvider, http: HttpClient, clock: Arc<dyn Clock>) -> Self {
        Self {
            http,
            reach: company.reach,
            clock,
            issuer: company.issuer,
            client_id: company.client_id,
            client_secret: company.client_secret,
            callback_url: format!("{}{CALLBACK_PATH}", company.origin),
            provider_name: provider_name_of(company.tenant_id),
            display_name: company.name,
            known: Mutex::default(),
        }
    }

    pub fn provider_name(&self) -> &str {
        &self.provider_name
    }

    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    pub fn is_issuer(&self, issuer: &str) -> bool {
        self.issuer == issuer
    }

    pub async fn authorization_url(&self, attempt: &SignInAttempt) -> Result<Url, OidcError> {
        let provider = self.provider(PROVIDER_KEPT_FOR).await?;
        let mut url = provider.authorization_endpoint.clone();
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("scope", "openid email profile")
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", &self.callback_url)
            .append_pair("state", &attempt.state())
            .append_pair("nonce", &attempt.nonce())
            .append_pair("code_challenge", &challenge_of(&attempt.code_verifier()))
            .append_pair("code_challenge_method", "S256");
        Ok(url)
    }

    pub async fn person_of(&self, code: &str, attempt: &SignInAttempt) -> Result<SignedInPerson, OidcError> {
        let provider = self.provider(PROVIDER_KEPT_FOR).await?;
        let token = self.id_token(&provider, code, attempt).await?;
        let nonce = attempt.nonce();
        let expected = Expected {
            issuer: &self.issuer,
            client_id: &self.client_id,
            nonce: &nonce,
            now: self.clock.now().unix_timestamp(),
        };
        let person = match id_token::person_of(&token, &provider.keys, &expected) {
            Err(TokenProblem::UnknownKey) => {
                let refreshed = self.provider(BETWEEN_KEY_REFRESHES).await?;
                id_token::person_of(&token, &refreshed.keys, &expected)
            }
            decided => decided,
        };
        person.map_err(|problem| OidcError::Refused(format!("its ID token {problem}")))
    }

    async fn provider(&self, max_age: Duration) -> Result<Arc<Provider>, OidcError> {
        let mut known = self.known.lock().await;
        let age = known.age_at(self.clock.monotonic());
        match &known.provider {
            Some(provider) if age.is_some_and(|age| age < max_age) => return Ok(Arc::clone(provider)),
            None if age.is_some_and(|age| age < PAUSE_AFTER_FAILURE) => {
                return Err(OidcError::Unavailable("it did not answer a moment ago".to_owned()));
            }
            _ => {}
        }

        let loaded = self.load_provider().await.map(Arc::new);
        known.checked_at = Some(self.clock.monotonic());
        match loaded {
            Ok(provider) => {
                known.provider = Some(Arc::clone(&provider));
                Ok(provider)
            }
            Err(error) => known.provider.clone().ok_or(error),
        }
    }

    async fn ask(
        &self,
        method: Method,
        url: &Url,
        headers: HeaderMap,
        body: Bytes,
    ) -> Result<(bool, Zeroizing<Vec<u8>>), OidcError> {
        ask_within(&self.http, self.reach.clone(), method, url, headers, body).await
    }

    pub async fn check(&self) -> Result<(), OidcError> {
        self.load_provider().await.map(drop)
    }

    async fn load_provider(&self) -> Result<Provider, OidcError> {
        let description_url = provider::description_url(&self.issuer)?;
        let (_, description) = self.ask(Method::GET, &description_url, HeaderMap::new(), Bytes::new()).await?;
        let description = provider::Description::parse(&description, &self.issuer)?;
        let (_, keys) = self.ask(Method::GET, &description.keys_url, HeaderMap::new(), Bytes::new()).await?;
        description.with_keys(&keys)
    }

    async fn id_token(
        &self,
        provider: &Provider,
        code: &str,
        attempt: &SignInAttempt,
    ) -> Result<Zeroizing<String>, OidcError> {
        let (headers, form) = self.token_request(provider, code, attempt);
        let (is_success, answer) = self.ask(Method::POST, &provider.token_endpoint, headers, form).await?;
        if !is_success {
            let reason = TokenRefusal::reason_in(&answer);
            return Err(OidcError::Refused(format!("it did not accept the code ({reason})")));
        }

        let answer = serde_json::from_slice::<TokenAnswer>(&answer).ok().and_then(|answer| answer.id_token);
        answer.map(Zeroizing::new).ok_or_else(|| OidcError::Unavailable("its answer has no ID token".to_owned()))
    }

    fn token_request(&self, provider: &Provider, code: &str, attempt: &SignInAttempt) -> (HeaderMap, Bytes) {
        let mut form = form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", &self.callback_url)
            .append_pair("code_verifier", &attempt.code_verifier());
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-www-form-urlencoded"));
        headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        match &self.client_secret {
            Some(secret) if provider.client_authentication == ClientAuthentication::Header => {
                headers.insert(header::AUTHORIZATION, basic_credentials(&self.client_id, secret));
            }
            Some(secret) => {
                form.append_pair("client_id", &self.client_id).append_pair("client_secret", secret);
            }
            None => {
                form.append_pair("client_id", &self.client_id);
            }
        }

        (headers, form.finish().into())
    }
}

pub async fn ask(
    http: &HttpClient,
    method: Method,
    url: &Url,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(bool, Zeroizing<Vec<u8>>), OidcError> {
    ask_within(http, Reach::Anywhere, method, url, headers, body).await
}

async fn ask_within(
    http: &HttpClient,
    reach: Reach,
    method: Method,
    url: &Url,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(bool, Zeroizing<Vec<u8>>), OidcError> {
    let is_question = method == Method::GET;
    let unavailable = |problem: String| OidcError::Unavailable(format!("{url}: {problem}"));
    let exchange = async {
        let request = HttpRequest { method, url, headers, body, reach };
        let response = http.send(request).await?;
        let status = response.status;
        Ok::<_, eggmail_http_client::HttpError>((status, response.body.read(MAX_ANSWER_BYTES).await?))
    };
    let (status, content) = timeout(REQUEST_TIMEOUT, exchange)
        .await
        .map_err(|_| unavailable("no answer in time".to_owned()))?
        .map_err(|error| unavailable(error.to_string()))?;
    if !content.is_complete {
        return Err(unavailable("the answer is too large".to_owned()));
    }

    if status.is_server_error() || (is_question && !status.is_success()) {
        return Err(unavailable(format!("it answered {}", status.as_u16())));
    }

    Ok((status.is_success(), Zeroizing::new(content.bytes)))
}

pub fn challenge_of(code_verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, code_verifier.as_bytes()))
}

fn basic_credentials(client_id: &str, secret: &str) -> HeaderValue {
    let encoded = |text: &str| byte_serialize(text.as_bytes()).collect::<String>();
    let pair = Zeroizing::new(format!("{}:{}", encoded(client_id), encoded(secret)));
    let mut value =
        HeaderValue::try_from(format!("Basic {}", STANDARD.encode(pair.as_bytes()))).expect("base64 is a header value");
    value.set_sensitive(true);
    value
}

fn printable(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(80).collect()
}
