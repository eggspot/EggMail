use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use eggmail_core::secrets::SecretPurpose;
use eggmail_core::{hex, ids, timestamps};
use eggmail_storage::records::{
    DashboardSession, DashboardUser, EndedSessions, PendingSignIn, RecoveryCode, SecondFactor, SecondFactorKind,
};
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::Api;
use super::answers::{self, Answer, Listing, optional_time};
use super::authentication::{Caller, SessionIdentity};
use super::call::Call;
use super::errors::ApiError;
use super::second_step::{NO_PASSKEYS, PasskeySite, credential_text, decoded};
use super::text::is_name;
use super::users;
use crate::security::api_keys::{digest_of, random_text};
use crate::security::one_time_codes::{AuthenticatorSecret, digest_of_recovery_code, recovery_codes};

const MOST_FACTORS: usize = 10;
const LONGEST_NAME: usize = 100;
const SHOWN_ID_BYTES: usize = 12;
const SECRET_BYTES: usize = 32;
const PRODUCT: &str = "EggMail";
const PENDING_FOR: std::time::Duration = std::time::Duration::from_mins(10);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FactorsAnswer {
    items: Vec<FactorAnswer>,
    recovery_codes_left: usize,
    has_passkeys: bool,
    needs_password: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FactorAnswer {
    id: String,
    kind: &'static str,
    name: String,
    created_at: String,
    last_used_at: Option<String>,
}

#[derive(Serialize)]
struct NewSecretAnswer {
    secret: String,
    address: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewPasskeyAnswer {
    token: String,
    challenge: String,
    site_id: String,
    user_id: String,
    user_name: String,
    algorithms: [i64; 3],
    known_credentials: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddedFactorAnswer {
    factor: FactorAnswer,
    recovery_codes: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryCodesAnswer {
    recovery_codes: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionShown {
    id: String,
    is_this_one: bool,
    address: Option<String>,
    program: Option<String>,
    signed_in_by: String,
    created_at: String,
    last_seen_at: String,
    expires_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewAppRequest {
    secret: String,
    code: String,
    name: Option<String>,
    password: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewPasskeyRequest {
    token: String,
    client_data: String,
    attestation: String,
    name: Option<String>,
    password: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordRequest {
    password: Option<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/me/second-factors", get(list_factors))
        .route("/me/second-factors/authenticator-app/start", post(start_app))
        .route("/me/second-factors/authenticator-app", post(add_app))
        .route("/me/second-factors/passkey/start", post(start_passkey))
        .route("/me/second-factors/passkey", post(add_passkey))
        .route("/me/second-factors/{id}", delete(remove_factor))
        .route("/me/recovery-codes", post(renew_recovery_codes))
        .route("/me/sessions", get(list_sessions).delete(end_other_sessions))
        .route("/me/sessions/{id}", delete(end_session))
}

async fn list_factors(call: Call) -> Answer {
    let (_, session, user) = own_account(&call).await?;
    let config = &call.api.storage.config;
    let factors = config.second_factors(user.id).await?;
    answers::ok(&FactorsAnswer {
        items: factors.iter().map(factor_answer).collect(),
        recovery_codes_left: config.recovery_codes_left(user.id).await?,
        has_passkeys: PasskeySite::of(&call.api).is_some(),
        needs_password: session.has_password,
    })
}

async fn start_app(call: Call) -> Answer {
    let (_, _, user) = own_account(&call).await?;
    let secret = AuthenticatorSecret::generate();
    answers::ok(&NewSecretAnswer { secret: secret.to_text(), address: secret.address(PRODUCT, &user.user_name) })
}

async fn add_app(call: Call) -> Answer {
    let (caller, session, user) = own_account(&call).await?;
    let request: NewAppRequest = call.read().await?;
    let secret = AuthenticatorSecret::parse(&request.secret);
    let secret = secret.ok_or_else(|| ApiError::invalid("secret", "Use the secret of the start request."))?;
    let now = call.api.clock.now();
    let step = secret.step_of(&request.code, now);
    let step =
        step.ok_or_else(|| ApiError::invalid("code", "The code is not correct. Check the clock of the phone."))?;
    confirm_password(&call, &caller, &session, &user, request.password).await?;
    let protected = call.api.secrets.protect(secret.as_bytes(), SecretPurpose::SecondFactor);
    let factor = SecondFactor {
        id: ids::new_id_at(now),
        user_id: user.id,
        kind: SecondFactorKind::AuthenticatorApp,
        name: checked_name(request.name, "Authenticator app")?,
        secret_protected: Some(protected.map_err(ApiError::failed)?),
        credential: None,
        public_key: None,
        sign_count: 0,
        last_step: step,
        created_at: now,
        last_used_at: Some(now),
    };
    add(&call, &user, factor).await
}

async fn start_passkey(call: Call) -> Answer {
    let (_, _, user) = own_account(&call).await?;
    let site = PasskeySite::of(&call.api).ok_or_else(|| ApiError::conflict(NO_PASSKEYS).reason("no_public_url"))?;
    let config = &call.api.storage.config;
    let (token, challenge) = (random_text::<SECRET_BYTES>(), random_text::<SECRET_BYTES>());
    let now = call.api.clock.now();
    let pending = PendingSignIn {
        token_hash: digest_of(&token),
        user_id: Some(user.id),
        challenge: decoded(&challenge)?,
        is_remembered: false,
        expires_at: now + PENDING_FOR,
    };
    config.add_pending_sign_in(&pending, now).await?;
    let known = config.second_factors(user.id).await?;
    answers::ok(&NewPasskeyAnswer {
        token,
        challenge,
        site_id: site.id().to_owned(),
        user_id: URL_SAFE_NO_PAD.encode(user.id.as_bytes()),
        user_name: user.user_name,
        algorithms: eggmail_webauthn::ALGORITHMS,
        known_credentials: known.iter().filter_map(credential_text).collect(),
    })
}

async fn add_passkey(call: Call) -> Answer {
    let (caller, session, user) = own_account(&call).await?;
    let request: NewPasskeyRequest = call.read().await?;
    let site = PasskeySite::of(&call.api).ok_or_else(|| ApiError::conflict(NO_PASSKEYS).reason("no_public_url"))?;
    let config = &call.api.storage.config;
    let now = call.api.clock.now();
    let token_hash = digest_of(&request.token);
    let pending = config.pending_sign_in(&token_hash, now).await?.filter(|pending| pending.user_id == Some(user.id));
    let pending = pending.ok_or_else(|| ApiError::conflict("This took too long. Start again.").reason("expired"))?;
    let (client_data, attestation) = (decoded(&request.client_data)?, decoded(&request.attestation)?);
    let registered = site.as_site().check_registration(&pending.challenge, &client_data, &attestation);
    let registered = registered.map_err(|problem| ApiError::invalid("attestation", problem.to_string()))?;
    confirm_password(&call, &caller, &session, &user, request.password).await?;
    config.finish_pending_sign_in(&token_hash).await?;
    let factor = SecondFactor {
        id: ids::new_id_at(now),
        user_id: user.id,
        kind: SecondFactorKind::Passkey,
        name: checked_name(request.name, "Passkey")?,
        secret_protected: None,
        credential: Some(registered.credential),
        public_key: Some(registered.public_key),
        sign_count: i64::from(registered.sign_count),
        last_step: 0,
        created_at: now,
        last_used_at: None,
    };
    add(&call, &user, factor).await
}

async fn add(call: &Call, user: &DashboardUser, factor: SecondFactor) -> Answer {
    let config = &call.api.storage.config;
    let known = config.second_factors(user.id).await?;
    if known.len() >= MOST_FACTORS {
        return Err(ApiError::conflict(format!("At most {MOST_FACTORS} second steps.")).reason("too_many"));
    }

    let codes = known.is_empty().then(recovery_codes);
    let stored = stored_codes(call, user, codes.as_deref().unwrap_or_default());
    config.add_second_factor(&factor, &stored).await.map_err(|error| {
        if error.is_conflict() {
            ApiError::conflict("This passkey is already registered.").reason("passkey_exists")
        } else {
            error.into()
        }
    })?;
    call.note_object(&factor.name);
    let answer = AddedFactorAnswer { factor: factor_answer(&factor), recovery_codes: codes };
    Ok(answers::json(StatusCode::CREATED, &answer))
}

async fn remove_factor(call: Call) -> Answer {
    let (caller, session, user) = own_account(&call).await?;
    let request = if call.has_body() { call.read().await? } else { PasswordRequest::default() };
    confirm_password(&call, &caller, &session, &user, request.password).await?;
    let unknown = || ApiError::not_found("This second step is not one of yours.");
    let id = call.path_id("id").ok_or_else(unknown)?;
    if !call.api.storage.config.delete_second_factor(user.id, id).await? {
        return Err(unknown());
    }

    answers::no_content()
}

async fn renew_recovery_codes(call: Call) -> Answer {
    let (caller, session, user) = own_account(&call).await?;
    let request: PasswordRequest = call.read().await?;
    confirm_password(&call, &caller, &session, &user, request.password).await?;
    if !user.has_second_factor {
        return Err(ApiError::conflict("Recovery codes belong to a second step. Set one up first.").reason("no_factor"));
    }

    let codes = recovery_codes();
    call.api.storage.config.replace_recovery_codes(user.id, &stored_codes(&call, &user, &codes)).await?;
    answers::ok(&RecoveryCodesAnswer { recovery_codes: codes })
}

async fn list_sessions(call: Call) -> Answer {
    let (_, session, user) = own_account(&call).await?;
    let sessions = call.api.storage.config.sessions_of_user(user.id, call.api.clock.now()).await?;
    let items = sessions.into_iter().map(|each| session_shown(each, &session.id_hash)).collect();
    answers::ok(&Listing { items, next_cursor: None })
}

async fn end_session(call: Call) -> Answer {
    let (_, _, user) = own_account(&call).await?;
    let config = &call.api.storage.config;
    let sessions = config.sessions_of_user(user.id, call.api.clock.now()).await?;
    let wanted = call.path_value("id");
    let ended = sessions.iter().find(|session| shown_id(&session.id_hash) == wanted);
    let ended = ended.ok_or_else(|| ApiError::not_found("This session has ended already."))?;
    config.delete_dashboard_session(&ended.id_hash).await?;
    answers::no_content()
}

async fn end_other_sessions(call: Call) -> Answer {
    let (_, session, user) = own_account(&call).await?;
    let others = EndedSessions::AllExcept(session.id_hash);
    call.api.storage.config.update_dashboard_user(user.id, &Default::default(), &others).await?;
    answers::no_content()
}

async fn own_account(call: &Call) -> Result<(Caller, SessionIdentity, DashboardUser), ApiError> {
    let caller = call.authenticate().await?;
    let session = caller.session().cloned();
    let session = session.ok_or_else(|| ApiError::forbidden("Only a person who is signed in has an account here."))?;
    let user = call.api.storage.config.dashboard_user(session.user_id).await?;
    let user = user.ok_or_else(|| ApiError::unauthorized("The session has ended. Sign in again."))?;
    Ok((caller, session, user))
}

async fn confirm_password(
    call: &Call,
    caller: &Caller,
    session: &SessionIdentity,
    user: &DashboardUser,
    password: Option<String>,
) -> Result<(), ApiError> {
    if !session.has_password {
        return Ok(());
    }

    let password = password.filter(|password| !password.is_empty());
    let password = password.ok_or_else(|| ApiError::invalid("password", "Confirm this with your password."))?;
    users::check_password_of(call, caller, user.id, "password", password).await.map(drop)
}

fn stored_codes(call: &Call, user: &DashboardUser, codes: &[String]) -> Vec<RecoveryCode> {
    let created_at = call.api.clock.now();
    let to_stored =
        |code: &String| RecoveryCode { code_hash: digest_of_recovery_code(code), user_id: user.id, created_at };
    codes.iter().map(to_stored).collect()
}

fn checked_name(name: Option<String>, default: &str) -> Result<String, ApiError> {
    let name = name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
    let name = name.unwrap_or_else(|| default.to_owned());
    if is_name(&name, LONGEST_NAME) {
        return Ok(name);
    }

    Err(ApiError::invalid("name", format!("Use 1 to {LONGEST_NAME} characters without control characters.")))
}

fn factor_answer(factor: &SecondFactor) -> FactorAnswer {
    FactorAnswer {
        id: ids::compact(factor.id),
        kind: factor.kind.name(),
        name: factor.name.clone(),
        created_at: timestamps::iso_milliseconds(factor.created_at),
        last_used_at: optional_time(factor.last_used_at),
    }
}

fn shown_id(id_hash: &[u8]) -> String {
    hex::encode(&id_hash[..id_hash.len().min(SHOWN_ID_BYTES)])
}

fn session_shown(session: DashboardSession, own_id_hash: &[u8]) -> SessionShown {
    SessionShown {
        id: shown_id(&session.id_hash),
        is_this_one: session.id_hash == own_id_hash,
        address: session.address,
        program: session.program,
        signed_in_by: session.signed_in_by,
        created_at: timestamps::iso_milliseconds(session.created_at),
        last_seen_at: timestamps::iso_milliseconds(session.last_seen_at),
        expires_at: timestamps::iso_milliseconds(session.expires_at),
    }
}
