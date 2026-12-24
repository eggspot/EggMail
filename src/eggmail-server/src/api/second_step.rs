use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use eggmail_core::secrets::SecretPurpose;
use eggmail_storage::records::{DashboardUser, PendingSignIn, SecondFactor, SecondFactorKind};
use eggmail_webauthn::{Assertion, KnownKey, Site};
use http::{HeaderValue, header};
use serde::{Deserialize, Serialize};

use super::Api;
use super::answers::{self, Answer};
use super::call::Call;
use super::errors::ApiError;
use super::sessions::{
    self, AttemptCookie, SESSION_COOKIE, SignInOrigin, SignInResult, cookie_value, note_sign_in, session_answer,
};
use crate::security::api_keys::{digest_of, random_text};
use crate::security::auth_throttle::user_key;
use crate::security::one_time_codes::{AuthenticatorSecret, digest_of_recovery_code};

const PENDING_COOKIE: AttemptCookie = AttemptCookie { name: "eggmail_second_step", path: "/session" };
const PENDING_FOR: Duration = Duration::from_secs(sessions::ATTEMPT_SECONDS as u64);
const SECRET_BYTES: usize = 32;
const EXPIRED: &str = "This sign-in took too long. Start again.";
const WRONG: &str = "The code is not correct, or it was used before.";
pub const NO_PASSKEYS: &str = "Passkeys need Dashboard:PublicUrl, the address people open this server with.";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SecondStepAnswer {
    second_step: SecondStep,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SecondStep {
    kinds: Vec<&'static str>,
    passkey: Option<PasskeyQuestion>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyQuestion {
    pub challenge: String,
    pub site_id: String,
    pub credentials: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecondStepRequest {
    code: Option<String>,
    recovery_code: Option<String>,
    passkey: Option<PasskeyAnswer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PasskeySignInRequest {
    passkey: PasskeyAnswer,
    #[serde(default)]
    remember: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PasskeyAnswer {
    credential: String,
    client_data: String,
    authenticator_data: String,
    signature: String,
}

pub struct PasskeySite {
    id: String,
    origin: String,
}

impl PasskeySite {
    pub fn of(api: &Api) -> Option<Self> {
        let origin = api.settings().dashboard.public_origin()?;
        let id = url::Url::parse(&origin).ok()?.host_str()?.to_owned();
        Some(Self { id, origin })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn as_site(&self) -> Site<'_> {
        Site { id: &self.id, origin: &self.origin }
    }
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/session/second-step", post(finish))
        .route("/session/passkey/start", post(start_passkey))
        .route("/session/passkey", post(sign_in_with_passkey))
}

pub async fn ask(call: &Call, user: &DashboardUser, wants_to_stay: bool) -> Answer {
    let factors = call.api.storage.config.second_factors(user.id).await?;
    let (token, challenge) = (random_text::<SECRET_BYTES>(), random_text::<SECRET_BYTES>());
    remember_pending(call, &token, &challenge, Some(user), wants_to_stay).await?;
    let mut kinds: Vec<&'static str> = factors.iter().map(|factor| factor.kind.name()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let credentials: Vec<String> = factors.iter().filter_map(credential_text).collect();
    let site = PasskeySite::of(&call.api).filter(|_| !credentials.is_empty());
    let passkey = site.map(|site| PasskeyQuestion { challenge, site_id: site.id, credentials });
    let mut answer = answers::accepted(&SecondStepAnswer { second_step: SecondStep { kinds, passkey } })?;
    answer.headers_mut().append(header::SET_COOKIE, cookie(call, &token));
    Ok(answer)
}

async fn finish(call: Call) -> Answer {
    let request: SecondStepRequest = call.read().await?;
    let (token, pending) = pending_of(&call).await?;
    let config = &call.api.storage.config;
    let user = match pending.user_id {
        Some(user_id) => config.dashboard_user(user_id).await?,
        None => None,
    };
    let user = user.ok_or_else(|| ApiError::unauthorized(EXPIRED))?;
    let throttle = &call.api.throttle;
    let (address, user_key) = (call.client.address.to_string(), user_key(&user.user_name));
    let check = throttle.check(&[&address, &user_key]).await;
    if let Some(retry_after) = check.retry_after {
        return Err(ApiError::rate_limited("Too many failed sign-in attempts. Try again later.", retry_after));
    }

    let Some(by) = verified(&call, &user, &pending, &request).await? else {
        throttle.record_failure(&[&address, &user_key]).await;
        note_sign_in(&call, Some(&user), &user.user_name, SignInResult::WrongSecondStep).await;
        return Err(ApiError::unauthorized(WRONG).reason("wrong_code"));
    };
    throttle.record_success(&check, &[&user_key]).await;
    if !config.finish_pending_sign_in(&digest_of(&token)).await? || !call.api.sessions.may_sign_in(&user).await? {
        return Err(ApiError::unauthorized(EXPIRED));
    }

    open(&call, &user, pending.is_remembered, by).await
}

async fn start_passkey(call: Call) -> Answer {
    let site = PasskeySite::of(&call.api).ok_or_else(|| ApiError::conflict(NO_PASSKEYS).reason("no_public_url"))?;
    let (token, challenge) = (random_text::<SECRET_BYTES>(), random_text::<SECRET_BYTES>());
    remember_pending(&call, &token, &challenge, None, false).await?;
    let mut answer = answers::ok(&PasskeyQuestion { challenge, site_id: site.id, credentials: Vec::new() })?;
    answer.headers_mut().append(header::SET_COOKIE, cookie(&call, &token));
    Ok(answer)
}

async fn sign_in_with_passkey(call: Call) -> Answer {
    let request: PasskeySignInRequest = call.read().await?;
    let (token, pending) = pending_of(&call).await?;
    let config = &call.api.storage.config;
    let address = call.client.address.to_string();
    let check = call.api.throttle.check(&[&address]).await;
    if let Some(retry_after) = check.retry_after {
        return Err(ApiError::rate_limited("Too many failed sign-in attempts. Try again later.", retry_after));
    }

    let credential = decoded(&request.passkey.credential)?;
    let factor = config.second_factor_by_credential(&credential).await?;
    let user = match &factor {
        Some(factor) if is_answer(&call, factor, &pending.challenge, &request.passkey).await? => {
            config.dashboard_user(factor.user_id).await?
        }
        _ => None,
    };
    let Some(user) = user else {
        call.api.throttle.record_failure(&[&address]).await;
        note_sign_in(&call, None, "passkey", SignInResult::UnknownPasskey).await;
        return Err(ApiError::unauthorized("This passkey is not known here.").reason("unknown_passkey"));
    };
    if !config.finish_pending_sign_in(&digest_of(&token)).await? || !call.api.sessions.may_sign_in(&user).await? {
        return Err(ApiError::unauthorized(EXPIRED));
    }

    sessions::refuse_other_sign_in(&call, &user).await?;
    open(&call, &user, request.remember, "passkey").await
}

async fn open(call: &Call, user: &DashboardUser, wants_to_stay: bool, by: &'static str) -> Answer {
    let previous = cookie_value(call.headers(), SESSION_COOKIE);
    let origin = SignInOrigin::of(call, by);
    let session = call.api.sessions.open(user, previous, wants_to_stay, &origin).await?;
    let session = session.ok_or_else(|| ApiError::unauthorized(EXPIRED))?;
    note_sign_in(call, Some(user), &user.user_name, SignInResult::Done(by)).await;
    let mut answer = session_answer(call, user, &session)?;
    answer.headers_mut().append(header::SET_COOKIE, cookie(call, ""));
    Ok(answer)
}

async fn verified(
    call: &Call,
    user: &DashboardUser,
    pending: &PendingSignIn,
    request: &SecondStepRequest,
) -> Result<Option<&'static str>, ApiError> {
    let config = &call.api.storage.config;
    if let Some(code) = &request.recovery_code {
        let is_used = config.use_recovery_code(user.id, &digest_of_recovery_code(code)).await?;
        return Ok(is_used.then_some("recovery_code"));
    }

    let factors = config.second_factors(user.id).await?;
    if let Some(code) = &request.code {
        let now = call.api.clock.now();
        for factor in factors.iter().filter(|factor| factor.kind == SecondFactorKind::AuthenticatorApp) {
            let protected = factor.secret_protected.as_deref().unwrap_or_default();
            let secret =
                call.api.secrets.unprotect(protected, SecretPurpose::SecondFactor).map_err(ApiError::failed)?;
            let step = AuthenticatorSecret::of_bytes(secret).step_of(code, now);
            if let Some(step) = step
                && config.use_authenticator_step(factor.id, step, now).await?
            {
                return Ok(Some("authenticator_app"));
            }
        }

        return Ok(None);
    }

    let Some(answer) = &request.passkey else {
        return Err(ApiError::invalid("$", "Send code, recoveryCode or passkey."));
    };
    let credential = decoded(&answer.credential)?;
    let factor = factors.iter().find(|factor| factor.credential.as_deref() == Some(&credential));
    match factor {
        Some(factor) if is_answer(call, factor, &pending.challenge, answer).await? => Ok(Some("passkey")),
        _ => Ok(None),
    }
}

async fn is_answer(
    call: &Call,
    factor: &SecondFactor,
    challenge: &[u8],
    answer: &PasskeyAnswer,
) -> Result<bool, ApiError> {
    let site = PasskeySite::of(&call.api).ok_or_else(|| ApiError::conflict(NO_PASSKEYS).reason("no_public_url"))?;
    let (client_data, data) = (decoded(&answer.client_data)?, decoded(&answer.authenticator_data)?);
    let signature = decoded(&answer.signature)?;
    let assertion = Assertion { client_data: &client_data, authenticator_data: &data, signature: &signature };
    let key = KnownKey {
        public_key: factor.public_key.as_deref().unwrap_or_default(),
        sign_count: u32::try_from(factor.sign_count).unwrap_or(u32::MAX),
    };
    let Ok(sign_count) = site.as_site().check_sign_in(challenge, assertion, key) else {
        return Ok(false);
    };
    Ok(call.api.storage.config.use_passkey(factor.id, i64::from(sign_count), call.api.clock.now()).await?)
}

async fn remember_pending(
    call: &Call,
    token: &str,
    challenge: &str,
    user: Option<&DashboardUser>,
    is_remembered: bool,
) -> Result<(), ApiError> {
    let now = call.api.clock.now();
    let pending = PendingSignIn {
        token_hash: digest_of(token),
        user_id: user.map(|user| user.id),
        challenge: decoded(challenge)?,
        is_remembered,
        expires_at: now + PENDING_FOR,
    };
    Ok(call.api.storage.config.add_pending_sign_in(&pending, now).await?)
}

async fn pending_of(call: &Call) -> Result<(String, PendingSignIn), ApiError> {
    let token = cookie_value(call.headers(), PENDING_COOKIE.name).ok_or_else(|| ApiError::unauthorized(EXPIRED))?;
    let pending = call.api.storage.config.pending_sign_in(&digest_of(token), call.api.clock.now()).await?;
    Ok((token.to_owned(), pending.ok_or_else(|| ApiError::unauthorized(EXPIRED))?))
}

fn cookie(call: &Call, token: &str) -> HeaderValue {
    call.api.sessions.attempt_cookie(call.client, PENDING_COOKIE, token)
}

pub fn credential_text(factor: &SecondFactor) -> Option<String> {
    factor.credential.as_deref().map(|credential| URL_SAFE_NO_PAD.encode(credential))
}

pub fn decoded(text: &str) -> Result<Vec<u8>, ApiError> {
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).map_err(|_| ApiError::invalid("passkey", "Not base64url."))
}
