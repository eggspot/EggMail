use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use eggmail_core::log::LogLevel;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    DashboardRole, DashboardUser, DashboardUserChange, DashboardUserRemoval, DashboardUserUpdate, EndedSessions,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::answers::{self, Answer, optional_id};
use super::authentication::Caller;
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::query::parse_id;
use super::text::is_longer_than;
use super::{Api, BASE_PATH, LOG_SOURCE};
use crate::security::auth_throttle::user_key;
use crate::security::dashboard_accounts::{
    LONGEST_PASSWORD, NewAccount, generate_password, hash_of, password_problem, user_name_problem,
};
use crate::security::passwords;

const NAME_EXISTS: &str = "A user with this name already exists.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewUserRequest {
    user_name: Option<String>,
    password: Option<String>,
    role: Option<String>,
    tenant_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UserChangeRequest {
    enabled: Option<bool>,
    role: Option<String>,
    tenant_id: Option<String>,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UserAnswer {
    id: String,
    user_name: String,
    role: &'static str,
    tenant_id: Option<String>,
    enabled: bool,
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

pub fn admin_routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/users", get(list).post(create))
        .route("/users/{id}", get(show).patch(change).delete(remove))
        .route("/users/{id}/reset-password", post(reset_password))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let users = call.api.storage.config.dashboard_users().await?;
    answers::ok(&users.into_iter().map(|user| user_answer(user, None)).collect::<Vec<_>>())
}

async fn show(call: Call) -> Answer {
    call.admin().await?;
    answers::ok(&user_answer(find(&call).await?, None))
}

async fn create(call: Call) -> Answer {
    let admin = call.admin().await?;
    let request = call.read::<NewUserRequest>().await?;
    let mut errors = FieldErrors::default();
    let user_name = request.user_name.unwrap_or_default().trim().to_lowercase();
    if let Some(problem) = user_name_problem(&user_name) {
        errors.add("userName", problem);
    }

    let role = role_named(request.role.as_deref().unwrap_or_default(), &mut errors);
    let tenant_id = match role {
        Some(DashboardRole::Admin) => {
            refuse_tenant(request.tenant_id.as_deref(), &mut errors);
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

    let account = NewAccount {
        user_name: &user_name,
        password: request.password.as_deref().or(generated.as_deref()).unwrap_or_default(),
        role: role.unwrap_or(DashboardRole::Tenant),
        tenant_id,
        must_change_password: false,
    };
    let user = account.create(config, &*call.api.clock).await.map_err(|error| {
        if error.is_conflict() { ApiError::invalid("userName", NAME_EXISTS) } else { error.into() }
    })?;
    note(&call.api, "created", &admin, &user, &format!(", role={}", user.role.name()));
    let location = format!("{BASE_PATH}/admin/users/{}", ids::compact(user.id));
    answers::created(&location, &user_answer(user, generated))
}

async fn change(call: Call) -> Answer {
    let admin = call.admin().await?;
    let current = find(&call).await?;
    let request = call.read::<UserChangeRequest>().await?;
    let names_role_or_tenant = request.role.is_some() || request.tenant_id.is_some();
    if request.enabled.is_none() && !names_role_or_tenant {
        return Err(ApiError::invalid("$", "Send at least one of enabled, role or tenantId."));
    }

    let mut errors = FieldErrors::default();
    let new_role = request.role.as_deref().and_then(|role| role_named(role, &mut errors));
    let asked_tenant = request.tenant_id.as_deref();
    let tenant_id = if new_role.unwrap_or(current.role) == DashboardRole::Admin {
        refuse_tenant(asked_tenant, &mut errors);
        None
    } else if asked_tenant.is_some() || current.role == DashboardRole::Admin {
        active_tenant(&call.api, asked_tenant, &mut errors).await?
    } else {
        None
    };
    errors.check()?;
    let change = DashboardUserChange {
        enabled: request.enabled,
        role: new_role,
        tenant_id,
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
    let admin = call.admin().await?;
    let user = find(&call).await?;
    match call.api.storage.config.delete_dashboard_user(user.id).await? {
        DashboardUserRemoval::Removed => {}
        DashboardUserRemoval::NotFound => return Err(unknown_user()),
        DashboardUserRemoval::WouldRemoveLastAdmin => return Err(last_administrator()),
    }

    note(&call.api, "deleted", &admin, &user, "");
    answers::no_content()
}

async fn reset_password(call: Call) -> Answer {
    let admin = call.admin().await?;
    let current = find(&call).await?;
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
    let change = DashboardUserChange { password_hash: Some(hash_of(password).await?), ..DashboardUserChange::default() };
    let user = update(&call.api, current.id, &change, &EndedSessions::All, "The user was changed meanwhile.").await?;
    let detail = if generated.is_some() { ", password generated" } else { ", password supplied" };
    note(&call.api, "password reset", &admin, &user, detail);
    answers::ok(&user_answer(user, generated))
}

pub async fn change_own_password(call: Call) -> Answer {
    let caller = call.authenticate().await?;
    let Some(session) = caller.session() else {
        let detail = "Only a signed-in dashboard user can change a password; an API key cannot.";
        return Err(ApiError::forbidden(detail));
    };
    let request = call.read::<PasswordChangeRequest>().await?;
    let (current, new) =
        (request.current_password.unwrap_or_default(), request.new_password.unwrap_or_default());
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
    let throttle = &call.api.throttle;
    let (address, user_key) = (call.client.address.to_string(), user_key(&caller.name));
    let check = throttle.check(&[&address, &user_key]).await;
    if let Some(retry_after) = check.retry_after {
        return Err(ApiError::rate_limited("Too many failed password attempts. Try again later.", retry_after));
    }

    let user = call.api.storage.config.dashboard_user(session.user_id).await?;
    let user = user.ok_or_else(|| ApiError::unauthorized("The session has ended. Sign in again."))?;
    if !passwords::verify_in_background(current, Some(user.password_hash.clone())).await {
        throttle.record_failure(&[&address, &user_key]).await;
        return Err(ApiError::invalid("currentPassword", "The current password is not correct."));
    }

    throttle.record_success(&check, &[&user_key]).await;
    let change = DashboardUserChange {
        password_hash: Some(hash_of(&new).await?),
        only_if_password_hash: Some(user.password_hash),
        ..DashboardUserChange::default()
    };
    let other_sessions = EndedSessions::AllExcept(session.id_hash.clone());
    let changed_meanwhile = "The password was changed by someone else while this request ran. Sign in again with the \
                             new password.";
    let user = update(&call.api, session.user_id, &change, &other_sessions, changed_meanwhile).await?;
    note(&call.api, "password changed", &caller, &user, ", other sessions ended");
    answers::no_content()
}

async fn find(call: &Call) -> Result<DashboardUser, ApiError> {
    let id = call.path_id("id").ok_or_else(unknown_user)?;
    call.api.storage.config.dashboard_user(id).await?.ok_or_else(unknown_user)
}

async fn update(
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

fn unknown_user() -> ApiError {
    ApiError::not_found("User not found.")
}

fn last_administrator() -> ApiError {
    let detail = "This is the only enabled administrator. Create or enable another administrator first.";
    ApiError::conflict(detail).reason("last_admin")
}

fn role_named(name: &str, errors: &mut FieldErrors) -> Option<DashboardRole> {
    let role = DashboardRole::of_name(name).filter(|role| *role != DashboardRole::Member);
    if role.is_none() {
        errors.add("role", "Must be \"admin\" or \"tenant\".");
    }

    role
}

fn refuse_tenant(tenant_id: Option<&str>, errors: &mut FieldErrors) {
    if tenant_id.is_some() {
        errors.add("tenantId", "An administrator does not belong to a tenant.");
    }
}

async fn active_tenant(
    api: &Api,
    tenant_id: Option<&str>,
    errors: &mut FieldErrors,
) -> Result<Option<Uuid>, ApiError> {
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
    let message = format!("Dashboard user {action}: actor {}, user {id} ({name}){detail}", actor.name);
    api.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
}

fn user_answer(user: DashboardUser, password: Option<String>) -> UserAnswer {
    UserAnswer {
        id: ids::compact(user.id),
        user_name: user.user_name,
        role: user.role.name(),
        tenant_id: optional_id(user.tenant_id),
        enabled: user.enabled,
        created_at: timestamps::iso_milliseconds(user.created_at),
        password,
    }
}
