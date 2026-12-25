use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::{delete, get, post, put};
use eggmail_core::log::LogLevel;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    DashboardRole, DashboardUser, DashboardUserChange, DashboardUserRemoval, DashboardUserUpdate, EndedSessions,
    ExternalLogin, UserAccessToken,
};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::answers::{self, Answer, optional_id};
use super::authentication::{AdminScope, Caller};
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::external_ids;
use super::json::even_null;
use super::mail::app_passwords;
use super::query::parse_id;
use super::text::{is_longer_than, is_name};
use super::{Api, BASE_PATH, LOG_SOURCE};
use crate::company_policy::CompanyPolicy;
use crate::security::api_keys::{self, KeyKind};
use crate::security::auth_throttle::user_key;
use crate::security::dashboard_accounts::{
    LONGEST_PASSWORD, NewAccount, generate_password, hash_of, password_problem, user_name_problem,
};
use crate::security::passwords::HashingPlace;
use crate::settings::oidc::is_provider_name;

pub(super) const NAME_EXISTS: &str = "A user with this name already exists.";
const ADMINISTRATORS_ONLY: &str = "Only an administrator can manage administrators.";
const LONGEST_SUBJECT: usize = 255;
const ACCESS_TOKEN_SECONDS: RangeInclusive<u64> = 60..=3600;
const DEFAULT_ACCESS_TOKEN_SECONDS: u64 = 900;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewUserRequest {
    user_name: Option<String>,
    password: Option<String>,
    role: Option<String>,
    tenant_id: Option<String>,
    external_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UserChangeRequest {
    enabled: Option<bool>,
    role: Option<String>,
    tenant_id: Option<String>,
    #[serde(default, deserialize_with = "even_null")]
    external_id: Option<Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalLoginRequest {
    subject: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordResetRequest {
    password: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PasswordChangeRequest {
    current_password: Option<String>,
    new_password: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AccessTokenRequest {
    expires_in_seconds: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccessTokenAnswer {
    token: String,
    expires_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UserAnswer {
    id: String,
    user_name: String,
    role: &'static str,
    tenant_id: Option<String>,
    enabled: bool,
    external_id: Option<String>,
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    external_logins: Option<Vec<ExternalLoginAnswer>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

#[derive(Serialize)]
struct ExternalLoginAnswer {
    provider: String,
    subject: String,
}

pub fn admin_routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/users", get(list).post(create))
        .route("/users/{id}", get(show).patch(change).delete(remove))
        .route("/users/{id}/reset-password", post(reset_password))
        .route("/users/{id}/external-logins/{provider}", put(link_login).delete(unlink_login))
        .route("/users/{id}/access-tokens", post(mint_token).delete(revoke_tokens))
        .route("/users/{id}/app-passwords", get(list_app_passwords).post(create_app_password))
        .route("/users/{id}/app-passwords/{passwordId}", delete(remove_app_password))
}

async fn list(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let mut query = call.query();
    let (tenant_id, external_id) = (query.id("tenantId"), query.text(external_ids::FIELD, external_ids::LONGEST));
    query.check()?;
    let config = &call.api.storage.config;
    let mut users = match tenant_id {
        Some(tenant_id) => config.dashboard_users_of_tenant(tenant_id).await?,
        None => config.dashboard_users().await?,
    };
    users.retain(|user| may_manage(&admin, user) && (external_id.is_none() || user.external_id == external_id));
    answers::ok(&users.into_iter().map(|user| user_answer(user, None)).collect::<Vec<_>>())
}

async fn show(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    let logins = call.api.storage.config.external_logins(user.id).await?;
    let external_logins = Some(logins.into_iter().map(login_answer).collect());
    answers::ok(&UserAnswer { external_logins, ..user_answer(user, None) })
}

async fn create(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let request = call.read::<NewUserRequest>().await?;
    let mut errors = FieldErrors::default();
    let user_name = request.user_name.unwrap_or_default().trim().to_lowercase();
    if let Some(problem) = user_name_problem(&user_name) {
        errors.add("userName", problem);
    }

    let role = role_named(request.role.as_deref().unwrap_or_default(), &mut errors);
    check_may_give(&admin, role)?;
    external_ids::check(request.external_id.as_deref(), &mut errors);
    let tenant_id = match role {
        Some(DashboardRole::Admin) => {
            refuse_tenant(request.tenant_id.as_deref(), &mut errors);
            refuse_external_id(request.external_id.as_deref(), &mut errors);
            None
        }
        Some(_) => active_tenant(&call.api, request.tenant_id.as_deref(), &mut errors).await?,
        None => None,
    };
    let generated = request.password.is_none().then(generate_password);
    if let Some(problem) = request.password.as_deref().and_then(password_problem) {
        errors.add("password", problem);
    }

    errors.check()?;
    let config = &call.api.storage.config;
    if config.find_dashboard_user(&user_name).await?.is_some() {
        return Err(ApiError::invalid("userName", NAME_EXISTS));
    }

    let external_id = request.external_id.as_deref();
    refuse_taken_external_id(&call.api, tenant_id, external_id, None).await?;
    let account = NewAccount {
        user_name: &user_name,
        password: request.password.as_deref().or(generated.as_deref()).unwrap_or_default(),
        role: role.unwrap_or(DashboardRole::Tenant),
        tenant_id,
        external_id,
        display_name: None,
        scopes: None,
        must_change_password: false,
    };
    let user = match account.create(config, &*call.api.clock).await {
        Ok(user) => user,
        Err(error) if error.is_conflict() => {
            refuse_taken_external_id(&call.api, tenant_id, external_id, None).await?;
            return Err(ApiError::invalid("userName", NAME_EXISTS));
        }
        Err(error) => return Err(error.into()),
    };
    note(&call.api, "created", &admin, &user, &format!(", role={}", user.role.name()));
    let location = format!("{BASE_PATH}/admin/users/{}", ids::compact(user.id));
    answers::created(&location, &user_answer(user, generated))
}

async fn change(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let current = find(&call, &admin).await?;
    let request = call.read::<UserChangeRequest>().await?;
    let names_role_or_tenant = request.role.is_some() || request.tenant_id.is_some();
    if request.enabled.is_none() && request.external_id.is_none() && !names_role_or_tenant {
        return Err(ApiError::invalid("$", "Send at least one of enabled, role, tenantId or externalId."));
    }

    let mut errors = FieldErrors::default();
    let new_role = request.role.as_deref().and_then(|role| role_named(role, &mut errors));
    check_may_give(&admin, new_role)?;
    let asked_tenant = request.tenant_id.as_deref();
    let asked_external_id = request.external_id.as_ref().and_then(Option::as_deref);
    external_ids::check(asked_external_id, &mut errors);
    let tenant_id = if new_role.unwrap_or(current.role) == DashboardRole::Admin {
        refuse_tenant(asked_tenant, &mut errors);
        refuse_external_id(asked_external_id, &mut errors);
        None
    } else if asked_tenant.is_some() || current.role == DashboardRole::Admin {
        active_tenant(&call.api, asked_tenant, &mut errors).await?
    } else {
        None
    };
    errors.check()?;
    let is_moved = tenant_id.is_some() && tenant_id != current.tenant_id;
    if is_moved || request.external_id.is_some() {
        let external_id = match &request.external_id {
            Some(external_id) => external_id.as_deref(),
            None => current.external_id.as_deref(),
        };
        refuse_taken_external_id(&call.api, tenant_id.or(current.tenant_id), external_id, Some(current.id)).await?;
    }

    let change = DashboardUserChange {
        enabled: request.enabled,
        role: new_role,
        tenant_id,
        external_id: request.external_id,
        ..DashboardUserChange::default()
    };
    let ends_sessions = request.enabled == Some(false) || names_role_or_tenant;
    let ended = if ends_sessions { EndedSessions::All } else { EndedSessions::None };
    let changed_meanwhile = "The user was changed by someone else while this request ran. Reload and try again.";
    let user = update(&call.api, current.id, &change, &ended, changed_meanwhile).await?;
    let tenant = user.tenant_id.map_or_else(|| "-".to_owned(), ids::compact);
    let detail = format!(", enabled={} role={} tenant={tenant}", user.enabled, user.role.name());
    note(&call.api, "updated", &admin, &user, &detail);
    answers::ok(&user_answer(user, None))
}

async fn remove(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    match call.api.storage.config.delete_dashboard_user(user.id, false).await? {
        DashboardUserRemoval::Removed => {}
        DashboardUserRemoval::NotFound => return Err(unknown_user()),
        DashboardUserRemoval::WouldRemoveLastAdmin => return Err(last_administrator()),
    }

    note(&call.api, "deleted", &admin, &user, "");
    answers::no_content()
}

async fn reset_password(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let current = find(&call, &admin).await?;
    if admin.session().is_some_and(|session| session.user_id == current.id) {
        let detail = "Use the change-password form (POST /me/password) for your own password.";
        return Err(ApiError::conflict(detail));
    }

    let request = call.read::<PasswordResetRequest>().await?;
    if let Some(problem) = request.password.as_deref().and_then(password_problem) {
        return Err(ApiError::invalid("password", problem));
    }

    let generated = request.password.is_none().then(generate_password);
    let password = request.password.as_deref().or(generated.as_deref()).unwrap_or_default();
    let change =
        DashboardUserChange { password_hash: Some(hash_of(password).await?), ..DashboardUserChange::default() };
    let user = update(&call.api, current.id, &change, &EndedSessions::All, "The user was changed meanwhile.").await?;
    let detail = if generated.is_some() { ", password generated" } else { ", password supplied" };
    note(&call.api, "password reset", &admin, &user, detail);
    answers::ok(&user_answer(user, generated))
}

async fn link_login(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    let request = call.read::<ExternalLoginRequest>().await?;
    let (provider, subject) = (call.path_value("provider"), request.subject.unwrap_or_default());
    let mut errors = FieldErrors::default();
    if !is_provider_name(provider) {
        errors.add("provider", "Use 1 to 40 lower case letters, digits and dashes.");
    }

    if !is_name(&subject, LONGEST_SUBJECT) {
        errors.add("subject", "The user's id at the provider is required: 1 to 255 characters.");
    }

    errors.check()?;
    let login =
        ExternalLogin { provider: provider.to_owned(), subject, user_id: user.id, created_at: call.api.clock.now() };
    call.api
        .storage
        .config
        .replace_external_login(&login)
        .await
        .map_err(|error| if error.is_conflict() { login_exists() } else { error.into() })?;
    note(&call.api, "linked", &admin, &user, &format!(", provider {provider}"));
    answers::ok(&login_answer(login))
}

async fn unlink_login(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    let provider = call.path_value("provider");
    if !is_provider_name(provider) || !call.api.storage.config.delete_external_login(user.id, provider).await? {
        return Err(ApiError::not_found("The user is not linked to this provider."));
    }

    note(&call.api, "unlinked", &admin, &user, &format!(", provider {provider}"));
    answers::no_content()
}

async fn mint_token(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    let request = if call.has_body() { call.read().await? } else { AccessTokenRequest::default() };
    let seconds = request.expires_in_seconds.unwrap_or(DEFAULT_ACCESS_TOKEN_SECONDS);
    if !ACCESS_TOKEN_SECONDS.contains(&seconds) {
        let (shortest, longest) = ACCESS_TOKEN_SECONDS.into_inner();
        return Err(ApiError::invalid("expiresInSeconds", format!("Must be from {shortest} to {longest}.")));
    }

    check_has_mail(&call.api, &user).await?;
    let (config, now) = (&call.api.storage.config, call.api.clock.now());
    let generated = api_keys::generate(KeyKind::Person);
    let token = UserAccessToken {
        token_hash: generated.digest,
        user_id: user.id,
        agent_connection_id: None,
        audience: None,
        created_at: now,
        expires_at: now + Duration::from_secs(seconds),
    };
    config.delete_expired_access_tokens(now).await?;
    config.add_access_token(&token).await?;
    note(&call.api, "access token created", &admin, &user, &format!(", valid for {seconds} s"));
    let expires_at = timestamps::iso_milliseconds(token.expires_at);
    Ok(answers::json(StatusCode::CREATED, &AccessTokenAnswer { token: generated.token, expires_at }))
}

async fn revoke_tokens(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    let revoked = call.api.storage.config.delete_access_tokens_of_user(user.id).await?;
    note(&call.api, "access tokens revoked", &admin, &user, &format!(", {revoked} of them"));
    answers::no_content()
}

async fn list_app_passwords(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    app_passwords::list_of(&call.api, user.id).await
}

async fn create_app_password(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    check_has_mail(&call.api, &user).await?;
    let place = format!("{BASE_PATH}/admin/users/{}/app-passwords", ids::compact(user.id));
    let answer = app_passwords::create_for(&call, user.id, &place).await?;
    note(&call.api, "app password created", &admin, &user, "");
    Ok(answer)
}

async fn remove_app_password(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Users).await?;
    let user = find(&call, &admin).await?;
    let answer = app_passwords::remove_of(&call, user.id).await?;
    note(&call.api, "app password deleted", &admin, &user, "");
    Ok(answer)
}

async fn check_has_mail(api: &Api, user: &DashboardUser) -> Result<(), ApiError> {
    let Some(tenant_id) = user.tenant_id.filter(|_| user.role != DashboardRole::Admin) else {
        let detail = "An administrator has no mail, so there is nothing to open.";
        return Err(ApiError::conflict(detail).reason("user_is_admin"));
    };
    if !user.enabled {
        return Err(ApiError::conflict("The user is disabled.").reason("user_disabled"));
    }

    if api.storage.config.tenant(tenant_id).await?.is_none_or(|tenant| !tenant.enabled) {
        return Err(ApiError::conflict("The tenant is suspended.").reason("tenant_disabled"));
    }

    Ok(())
}

pub async fn change_own_password(call: Call) -> Answer {
    let caller = call.authenticate().await?;
    let Some(session) = caller.session() else {
        let detail = "Only a signed-in dashboard user can change a password; an API key cannot.";
        return Err(ApiError::forbidden(detail));
    };
    let request = call.read::<PasswordChangeRequest>().await?;
    let (current, new) = (request.current_password.unwrap_or_default(), request.new_password.unwrap_or_default());
    let mut errors = FieldErrors::default();
    if current.is_empty() || is_longer_than(&current, LONGEST_PASSWORD) {
        errors.add("currentPassword", "The current password is required.");
    }

    if let Some(problem) = password_problem(&new) {
        errors.add("newPassword", problem);
    } else if new == current {
        errors.add("newPassword", "The new password must differ from the current one.");
    }

    errors.check()?;
    if let Some(problem) =
        caller.home_tenant.as_ref().and_then(|tenant| CompanyPolicy::of(tenant).password_problem(&new))
    {
        return Err(ApiError::invalid("newPassword", problem));
    }

    let current_hash = check_password_of(&call, &caller, session.user_id, "currentPassword", current).await?;
    let change = DashboardUserChange {
        password_hash: Some(hash_of(&new).await?),
        only_if_password_hash: Some(current_hash),
        ..DashboardUserChange::default()
    };
    let other_sessions = EndedSessions::AllExcept(session.id_hash.clone());
    let changed_meanwhile = "The password was changed by someone else while this request ran. Sign in again with the \
                             new password.";
    let user = update(&call.api, session.user_id, &change, &other_sessions, changed_meanwhile).await?;
    note(&call.api, "password changed", &caller, &user, ", other sessions ended");
    answers::no_content()
}

pub(super) async fn check_password_of(
    call: &Call,
    caller: &Caller,
    user_id: Uuid,
    field: &'static str,
    password: String,
) -> Result<String, ApiError> {
    let throttle = &call.api.throttle;
    let (address, user_key) = (call.client.address.to_string(), user_key(&caller.name));
    let place = HashingPlace::take().await;
    let check = throttle.check(&[&address, &user_key]).await;
    if let Some(retry_after) = check.retry_after {
        return Err(ApiError::rate_limited("Too many failed password attempts. Try again later.", retry_after));
    }

    let user = call.api.storage.config.dashboard_user(user_id).await?;
    let user = user.ok_or_else(|| ApiError::unauthorized("The session has ended. Sign in again."))?;
    if !place.verify(password, Some(user.password_hash.clone())).await {
        throttle.record_failure(&[&address, &user_key]).await;
        return Err(ApiError::invalid(field, "The current password is not correct."));
    }

    throttle.record_success(&check, &[&user_key]).await;
    Ok(user.password_hash)
}

async fn find(call: &Call, admin: &Caller) -> Result<DashboardUser, ApiError> {
    let id = call.path_id("id").ok_or_else(unknown_user)?;
    let user = call.api.storage.config.dashboard_user(id).await?;
    user.filter(|user| may_manage(admin, user)).ok_or_else(unknown_user)
}

fn may_manage(admin: &Caller, user: &DashboardUser) -> bool {
    admin.is_admin() || user.role != DashboardRole::Admin
}

fn check_may_give(admin: &Caller, role: Option<DashboardRole>) -> Result<(), ApiError> {
    if role == Some(DashboardRole::Admin) && !admin.is_admin() {
        return Err(ApiError::forbidden(ADMINISTRATORS_ONLY));
    }

    Ok(())
}

pub(super) async fn refuse_taken_external_id(
    api: &Api,
    tenant_id: Option<Uuid>,
    external_id: Option<&str>,
    own_id: Option<Uuid>,
) -> Result<(), ApiError> {
    let (Some(tenant_id), Some(external_id)) = (tenant_id, external_id) else {
        return Ok(());
    };
    let owner = api.storage.config.dashboard_user_by_external_id(tenant_id, external_id).await?;
    match owner.filter(|owner| Some(owner.id) != own_id) {
        Some(owner) => Err(external_ids::taken("user", owner.id)),
        None => Ok(()),
    }
}

fn login_exists() -> ApiError {
    ApiError::conflict("This login already belongs to another user.").reason("external_login_exists")
}

pub(super) async fn update(
    api: &Api,
    user_id: Uuid,
    change: &DashboardUserChange,
    ended: &EndedSessions,
    changed_meanwhile: &'static str,
) -> Result<DashboardUser, ApiError> {
    match api.storage.config.update_dashboard_user(user_id, change, ended).await? {
        DashboardUserUpdate::Applied(user) => Ok(user),
        DashboardUserUpdate::NotFound => Err(unknown_user()),
        DashboardUserUpdate::WouldRemoveLastAdmin => Err(last_administrator()),
        DashboardUserUpdate::ChangedMeanwhile => Err(ApiError::conflict(changed_meanwhile)),
    }
}

pub(super) fn unknown_user() -> ApiError {
    ApiError::not_found("User not found.")
}

fn last_administrator() -> ApiError {
    let detail = "This is the only enabled administrator. Create or enable another administrator first.";
    ApiError::conflict(detail).reason("last_admin")
}

fn role_named(name: &str, errors: &mut FieldErrors) -> Option<DashboardRole> {
    let role = DashboardRole::of_name(name);
    if role.is_none() {
        errors.add("role", "Must be \"admin\", \"tenant\" or \"member\".");
    }

    role
}

fn refuse_tenant(tenant_id: Option<&str>, errors: &mut FieldErrors) {
    if tenant_id.is_some() {
        errors.add("tenantId", "An administrator does not belong to a tenant.");
    }
}

fn refuse_external_id(external_id: Option<&str>, errors: &mut FieldErrors) {
    if external_id.is_some() {
        errors.add(external_ids::FIELD, "An administrator has no external id.");
    }
}

async fn active_tenant(api: &Api, tenant_id: Option<&str>, errors: &mut FieldErrors) -> Result<Option<Uuid>, ApiError> {
    let Some(tenant_id) = tenant_id.and_then(parse_id) else {
        errors.add("tenantId", "A tenant user needs a tenant id.");
        return Ok(None);
    };
    let problem = match api.storage.config.tenant(tenant_id).await? {
        Some(tenant) if tenant.enabled => return Ok(Some(tenant_id)),
        Some(_) => "The tenant is suspended.",
        None => "Unknown tenant.",
    };
    errors.add("tenantId", problem);
    Ok(None)
}

fn note(api: &Api, action: &str, actor: &Caller, user: &DashboardUser, detail: &str) {
    let (id, name) = (ids::compact(user.id), &user.user_name);
    let message = format!("Dashboard user {action}: actor {}, user {id} ({name}){detail}", actor.label());
    api.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
}

fn user_answer(user: DashboardUser, password: Option<String>) -> UserAnswer {
    UserAnswer {
        id: ids::compact(user.id),
        user_name: user.user_name,
        role: user.role.name(),
        tenant_id: optional_id(user.tenant_id),
        enabled: user.enabled,
        external_id: user.external_id,
        created_at: timestamps::iso_milliseconds(user.created_at),
        external_logins: None,
        password,
    }
}

fn login_answer(login: ExternalLogin) -> ExternalLoginAnswer {
    ExternalLoginAnswer { provider: login.provider, subject: login.subject }
}
