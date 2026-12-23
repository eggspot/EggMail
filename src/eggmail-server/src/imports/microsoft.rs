use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use eggmail_http_client::{HeaderMap, HeaderValue, HttpClient, Method, Url, header};
use serde::Deserialize;
use url::form_urlencoded;
use zeroize::Zeroizing;

use crate::error::{Result, ServerError};
use crate::oidc::attempt::SignInAttempt;
use crate::oidc::{OidcError, TokenRefusal, ask, challenge_of};
use crate::settings::Settings;

pub const CALLBACK_PATH: &str = "/api/v1/mail/imports/microsoft/callback";
const SCOPES: &str = "openid email profile offline_access https://outlook.office.com/IMAP.AccessAsUser.All";
const SIGN_IN_HOST: &str = "https://login.microsoftonline.com";
const MAIL_HOST: &str = "outlook.office365.com";
const MAIL_PORT: u16 = 993;

#[derive(Debug, Clone)]
pub struct MicrosoftEndpoints {
    pub authorization: Url,
    pub token: Url,
    pub mail_host: String,
    pub mail_port: u16,
}

pub struct MicrosoftAccount {
    pub user_name: String,
    pub refresh_token: Zeroizing<String>,
}

#[derive(Clone)]
pub struct MicrosoftSignIn {
    http: HttpClient,
    endpoints: Arc<MicrosoftEndpoints>,
    client_id: String,
    client_secret: Zeroizing<String>,
    callback_url: String,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: Option<String>,
    refresh_token: Option<String>,
    id_token: Option<String>,
}

#[derive(Deserialize)]
struct Identity {
    nonce: Option<String>,
    preferred_username: Option<String>,
    email: Option<String>,
}

impl MicrosoftEndpoints {
    pub fn of_tenant(tenant: &str) -> Result<Self> {
        let endpoint = |name: &str| {
            Url::parse(&format!("{SIGN_IN_HOST}/{tenant}/oauth2/v2.0/{name}"))
                .map_err(|_| ServerError::new("Import:Microsoft:Tenant does not name a tenant."))
        };
        Ok(Self {
            authorization: endpoint("authorize")?,
            token: endpoint("token")?,
            mail_host: MAIL_HOST.to_owned(),
            mail_port: MAIL_PORT,
        })
    }
}

impl Identity {
    fn of_token(token: &str) -> Option<Self> {
        let claims = token.split('.').nth(1)?;
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).ok()?).ok()
    }

    fn user_name(self) -> Option<String> {
        [self.preferred_username, self.email].into_iter().flatten().find(|name| name.contains('@'))
    }
}

impl MicrosoftSignIn {
    pub fn of_settings(
        settings: &Settings,
        http: HttpClient,
        endpoints: MicrosoftEndpoints,
    ) -> Result<Option<Self>> {
        let microsoft = &settings.import.microsoft;
        let (Some(client_id), Some(origin)) = (&microsoft.client_id, settings.dashboard.public_origin()) else {
            return Ok(None);
        };
        let client_secret = microsoft.client_secret.load().map_err(ServerError::new)?.unwrap_or_default();
        if client_secret.is_empty() {
            return Err(ServerError::new("The secret of Import:Microsoft:ClientSecret or its file is empty."));
        }

        Ok(Some(Self {
            http,
            endpoints: Arc::new(endpoints),
            client_id: client_id.trim().to_owned(),
            client_secret,
            callback_url: format!("{origin}{CALLBACK_PATH}"),
        }))
    }

    pub fn endpoints(&self) -> &MicrosoftEndpoints {
        &self.endpoints
    }

    pub fn authorization_url(&self, attempt: &SignInAttempt) -> Url {
        let mut url = self.endpoints.authorization.clone();
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("scope", SCOPES)
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", &self.callback_url)
            .append_pair("prompt", "select_account")
            .append_pair("state", &attempt.state())
            .append_pair("nonce", &attempt.nonce())
            .append_pair("code_challenge", &challenge_of(&attempt.code_verifier()))
            .append_pair("code_challenge_method", "S256");
        url
    }

    pub async fn account_of(&self, code: &str, attempt: &SignInAttempt) -> Result<MicrosoftAccount, OidcError> {
        let verifier = attempt.code_verifier();
        let tokens = self
            .tokens(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", &self.callback_url),
                ("code_verifier", &verifier),
            ])
            .await?;
        let identity = tokens.id_token.as_deref().and_then(Identity::of_token);
        let identity = identity.filter(|identity| identity.nonce.as_deref() == Some(attempt.nonce().as_str()));
        let user_name = identity.and_then(Identity::user_name);
        match (user_name, tokens.refresh_token) {
            (Some(user_name), Some(refresh_token)) => {
                Ok(MicrosoftAccount { user_name, refresh_token: Zeroizing::new(refresh_token) })
            }
            (None, _) => Err(OidcError::Refused("its ID token names no mail address for this attempt".to_owned())),
            (_, None) => Err(OidcError::Refused("it gave no lasting access".to_owned())),
        }
    }

    pub async fn access_token(&self, refresh_token: &str) -> Result<Zeroizing<String>, OidcError> {
        let tokens = self.tokens(&[("grant_type", "refresh_token"), ("refresh_token", refresh_token)]).await?;
        let token = tokens.access_token.map(Zeroizing::new);
        token.ok_or_else(|| OidcError::Unavailable("its answer has no access token".to_owned()))
    }

    async fn tokens(&self, grant: &[(&str, &str)]) -> Result<Tokens, OidcError> {
        let form = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(grant)
            .append_pair("client_id", &self.client_id)
            .append_pair("client_secret", &self.client_secret)
            .append_pair("scope", SCOPES)
            .finish();
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-www-form-urlencoded"));
        headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        let (is_success, answer) =
            ask(&self.http, Method::POST, &self.endpoints.token, headers, Bytes::from(form)).await?;
        if !is_success {
            let reason = TokenRefusal::reason_in(&answer);
            return Err(OidcError::Refused(format!("it gave no access ({reason})")));
        }

        serde_json::from_slice(&answer).map_err(|_| OidcError::Unavailable("its answer is not readable".to_owned()))
    }
}
