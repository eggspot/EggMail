use std::time::Duration;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::rand;
use eggmail_core::ids;
use eggmail_core::log::LogLevel;
use eggmail_storage::StorageError;
use eggmail_storage::records::{AgentConnection, UserAccessToken};
use http::header;
use serde::Serialize;
use url::form_urlencoded;

use super::{SCOPE, Site, refuse};
use crate::api::agents::metrics;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::{ApiError, ErrorCode};
use crate::api::{Api, LOG_SOURCE};
use crate::oidc::challenge_of;
use crate::security::api_keys::{self, KeyKind, NewApiKey};

const MAX_FORM_BYTES: usize = 16 * 1024;
const FORM: &str = "application/x-www-form-urlencoded";
const ACCESS_LASTS: Duration = Duration::from_hours(1);
pub const REFRESH_UNUSED_LASTS: Duration = Duration::from_hours(90 * 24);
const SAME_ANSWER_FOR: Duration = Duration::from_mins(1);
const REFRESH_SECRET_BYTES: usize = 32;

#[derive(Serialize)]
struct TokenAnswer {
    access_token: String,
    token_type: &'static str,
    expires_in: u64,
    refresh_token: String,
    scope: &'static str,
}

enum Refusal {
    Of(&'static str, &'static str),
    Failed(ApiError),
}

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        Self::Failed(error)
    }
}

impl From<StorageError> for Refusal {
    fn from(error: StorageError) -> Self {
        Self::Failed(error.into())
    }
}

struct Form(Vec<(String, String)>);

impl Form {
    async fn read(call: &Call) -> Result<Self, Refusal> {
        let content_type = call.headers().get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok());
        let content_type = content_type.and_then(|value| value.split(';').next()).unwrap_or_default().trim();
        if !content_type.eq_ignore_ascii_case(FORM) {
            return Err(Refusal::Of("invalid_request", "Send the parameters as application/x-www-form-urlencoded."));
        }

        let body = call.read_bytes(MAX_FORM_BYTES).await?;
        Ok(Self(form_urlencoded::parse(&body).into_owned().collect()))
    }

    fn value(&self, name: &str) -> Option<&str> {
        let value = self.0.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str());
        value.filter(|value| !value.is_empty())
    }

    fn required(&self, name: &str) -> Result<&str, Refusal> {
        self.value(name).ok_or(Refusal::Of("invalid_request", "A required parameter is missing."))
    }
}

pub async fn exchange(call: Call) -> Answer {
    let site = Site::of(&call.api)?;
    let refusal = match tokens_for(&call, &site).await {
        Ok(answer) => {
            metrics::TOKENS.add_for(&["issued"], 1);
            return answers::ok(&answer);
        }
        Err(refusal) => refusal,
    };
    match refusal {
        Refusal::Of(error, description) => {
            metrics::TOKENS.add_for(&["refused"], 1);
            refuse(error, description)
        }
        Refusal::Failed(error) => Err(error),
    }
}

async fn tokens_for(call: &Call, site: &Site) -> Result<TokenAnswer, Refusal> {
    let form = Form::read(call).await?;
    if !site.is_resource(form.value("resource")) {
        return Err(Refusal::Of("invalid_target", "This server gives tokens only for its own /mcp."));
    }

    let (connection, refresh) = match form.required("grant_type")? {
        "authorization_code" => first_tokens(&call.api, &form).await?,
        "refresh_token" => next_tokens(&call.api, &form).await?,
        _ => return Err(Refusal::Of("unsupported_grant_type", "Use authorization_code or refresh_token.")),
    };
    let access = api_keys::generate(KeyKind::AgentAccess);
    let now = call.api.clock.now();
    let token = UserAccessToken {
        token_hash: access.digest,
        user_id: connection.user_id,
        agent_connection_id: Some(connection.id),
        audience: Some(site.mcp_url.clone()),
        created_at: now,
        expires_at: now + ACCESS_LASTS,
    };
    call.api.storage.config.add_access_token(&token).await?;
    Ok(TokenAnswer {
        access_token: access.token,
        token_type: "Bearer",
        expires_in: ACCESS_LASTS.as_secs(),
        refresh_token: refresh.token,
        scope: SCOPE,
    })
}

async fn first_tokens(api: &Api, form: &Form) -> Result<(AgentConnection, NewApiKey), Refusal> {
    const REFUSED: Refusal = Refusal::Of("invalid_grant", "The code is unknown, used, expired or for another client.");
    let (code, verifier) = (form.required("code")?, form.required("code_verifier")?);
    let (client_id, redirect_uri) = (form.required("client_id")?, form.required("redirect_uri")?);
    let (config, now) = (&api.storage.config, api.clock.now());
    let code = config.take_oauth_code(&api_keys::digest_of(code), now).await?.ok_or(REFUSED)?;
    let challenge = challenge_of(verifier);
    let is_proven = verify_slices_are_equal(challenge.as_bytes(), code.code_challenge.as_bytes()).is_ok();
    if !is_proven || code.client_id != client_id || code.redirect_uri != redirect_uri {
        return Err(REFUSED);
    }

    let connection = config.agent_connection(code.agent_connection_id).await?.ok_or(REFUSED)?;
    let connection = usable(api, connection).await?;
    let refresh = api_keys::generate(KeyKind::AgentRefresh);
    let mut secret = [0; REFRESH_SECRET_BYTES];
    rand::fill(&mut secret).expect("the operating system provides random bytes");
    if !config.start_refresh_tokens(connection.id, &refresh.digest, &secret, now).await? {
        return Err(REFUSED);
    }

    Ok((connection, refresh))
}

async fn next_tokens(api: &Api, form: &Form) -> Result<(AgentConnection, NewApiKey), Refusal> {
    const REFUSED: Refusal = Refusal::Of("invalid_grant", "The refresh token is unknown, used or has expired.");
    let (presented, client_id) = (form.required("refresh_token")?, form.required("client_id")?);
    let (config, now) = (&api.storage.config, api.clock.now());
    let digest = api_keys::digest_of(presented);
    let connection = config.find_agent_connection_by_refresh_token(&digest).await?;
    let is_of_client = |connection: &AgentConnection| connection.client_id.as_deref() == Some(client_id);
    let connection = connection.filter(is_of_client).ok_or(REFUSED)?;
    let connection = usable(api, connection).await?;
    let secret = connection.refresh_secret.clone().ok_or(REFUSED)?;
    let is_current = |connection: &AgentConnection| connection.refresh_token_hash.as_deref() == Some(&digest[..]);
    let last_rotated_at = |connection: &AgentConnection| connection.refresh_token_rotated_at.unwrap_or(now);
    if is_current(&connection) && now - last_rotated_at(&connection) > REFRESH_UNUSED_LASTS {
        return Err(REFUSED);
    }

    let next = api_keys::derived(KeyKind::AgentRefresh, &secret, presented);
    if is_current(&connection) && config.rotate_refresh_token(&digest, &next.digest, now).await?.is_some() {
        return Ok((connection, next));
    }

    let connection = config.agent_connection(connection.id).await?.ok_or(REFUSED)?;
    let was_answered_with_next = connection.refresh_token_hash.as_ref() == Some(&next.digest);
    if was_answered_with_next && now - last_rotated_at(&connection) <= SAME_ANSWER_FOR {
        return Ok((connection, next));
    }

    end_after_reuse(api, &connection).await?;
    Err(REFUSED)
}

async fn end_after_reuse(api: &Api, connection: &AgentConnection) -> Result<(), StorageError> {
    metrics::TOKENS.add_for(&["reused"], 1);
    api.storage.config.revoke_agent_connection(connection.user_id, connection.id, api.clock.now()).await?;
    let message = format!(
        "the AI connection {} was ended: a refresh token that had been used before was used again, so somebody else \
         may have it",
        ids::compact(connection.id)
    );
    api.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
    Ok(())
}

async fn usable(api: &Api, connection: AgentConnection) -> Result<AgentConnection, Refusal> {
    match api.authenticator.agent_of(connection).await {
        Ok(caller) => Ok(caller.connection),
        Err(error) if matches!(error.code, ErrorCode::Unauthorized | ErrorCode::TenantDisabled) => {
            Err(Refusal::Of("invalid_grant", "The connection has ended or its owner may not use it any more."))
        }
        Err(error) => Err(error.into()),
    }
}

pub async fn revoke(call: Call) -> Answer {
    Site::of(&call.api)?;
    match forget(&call).await {
        Ok(()) => answers::ok(&serde_json::Map::new()),
        Err(Refusal::Of(error, description)) => refuse(error, description),
        Err(Refusal::Failed(error)) => Err(error),
    }
}

async fn forget(call: &Call) -> Result<(), Refusal> {
    let form = Form::read(call).await?;
    let token = form.required("token")?;
    let (config, digest) = (&call.api.storage.config, api_keys::digest_of(token));
    match KeyKind::of_token(token) {
        Some(KeyKind::AgentAccess) => {
            config.delete_access_token(&digest).await?;
        }
        Some(KeyKind::AgentRefresh) => {
            if let Some(connection) = config.find_agent_connection_by_refresh_token(&digest).await? {
                config.revoke_agent_connection(connection.user_id, connection.id, call.api.clock.now()).await?;
            }
        }
        _ => {}
    }

    Ok(())
}
