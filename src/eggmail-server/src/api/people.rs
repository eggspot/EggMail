use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, post};
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    DashboardRole, DashboardUser, DashboardUserChange, DashboardUserRemoval, EndedSessions, Mailbox, MailboxMember,
    MailboxPermission, Tenant,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::answers::{self, Answer, Listing};
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::external_ids;
use super::json::even_null;
use super::mailboxes::{self, NewMailbox};
use super::text::is_name;
use super::users::{NAME_EXISTS, refuse_taken_external_id, unknown_user, update};
use super::{Api, BASE_PATH};
use crate::company_policy::CompanyPolicy;
use crate::security::dashboard_accounts::{
    NewAccount, generate_password, hash_of, password_problem, user_name_problem,
};

const LONGEST_NAME: usize = 200;
const LAST_ADMINISTRATOR: &str =
    "This is the only administrator of the company with every right. Name another one first.";
const ABOVE_YOU: &str =
    "This person has rights you do not have, so only an administrator with every right changes them.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewPersonRequest {
    name: Option<String>,
    user_name: Option<String>,
    password: Option<String>,
    role: Option<String>,
    scopes: Option<Vec<String>>,
    external_id: Option<String>,
    mailbox: Option<NewPersonMailbox>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewPersonMailbox {
    address: Option<String>,
    quota_bytes: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersonChangeRequest {
    #[serde(default, deserialize_with = "even_null")]
    name: Option<Option<String>>,
    enabled: Option<bool>,
    role: Option<String>,
    #[serde(default, deserialize_with = "even_null")]
    scopes: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "even_null")]
    external_id: Option<Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordResetRequest {
    password: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PersonAnswer {
    id: String,
    user_name: String,
    name: Option<String>,
    role: &'static str,
    scopes: Option<Vec<&'static str>>,
    enabled: bool,
    has_second_factor: bool,
    external_id: Option<String>,
    created_at: String,
    mailboxes: Vec<PersonMailbox>,
    may_change: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

#[derive(Serialize)]
struct PersonMailbox {
    id: String,
    address: String,
    permission: &'static str,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/people", get(list).post(create))
        .route("/people/{id}", get(show).patch(change).delete(remove))
        .route("/people/{id}/reset-password", post(reset_password))
        .route("/people/{id}/sessions", delete(end_sessions))
        .route("/people/{id}/second-factors", delete(remove_second_factors))
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let config = &call.api.storage.config;
    let users = config.dashboard_users_of_tenant(caller.tenant.id).await?;
    let mut items = Vec::with_capacity(users.len());
    let mut mailboxes_of: HashMap<Uuid, Vec<PersonMailbox>> = HashMap::new();
    for (user_id, each) in config.mailboxes_of_people(caller.tenant.id).await? {
        mailboxes_of.entry(user_id).or_default().push(shown_mailbox(&each.mailbox, each.permission));
    }

    for user in users {
        let mailboxes = mailboxes_of.remove(&user.id).unwrap_or_default();
        items.push(person_answer(&caller, user, mailboxes, None));
    }

    answers::ok(&Listing { items, next_cursor: None })
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let user = find(&call, &caller).await?;
    let mailboxes = mailboxes_of(&call, user.id).await?;
    answers::ok(&person_answer(&caller, user, mailboxes, None))
}

async fn create(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let request: NewPersonRequest = call.read().await?;
    let mut errors = FieldErrors::default();
    let name = checked_name(request.name.as_deref(), &mut errors);
    let address = request.mailbox.as_ref().and_then(|mailbox| mailbox.address.as_deref());
    let user_name = request.user_name.as_deref().or(address).unwrap_or_default().trim().to_lowercase();
    if let Some(problem) = user_name_problem(&user_name) {
        errors.add("userName", problem);
    }

    let role = company_role(request.role.as_deref().unwrap_or("member"), &mut errors);
    let scopes = given_scopes(role, request.scopes.as_deref(), &mut errors);
    external_ids::check(request.external_id.as_deref(), &mut errors);
    let policy = CompanyPolicy::of(&caller.tenant);
    let given = request.password.as_deref();
    if let Some(problem) = given.and_then(|password| policy.password_problem(password).or(password_problem(password))) {
        errors.add("password", problem);
    }

    errors.check()?;
    refuse_more_rights(&caller, role, scopes.as_deref())?;
    let new_mailbox = match &request.mailbox {
        Some(mailbox) => {
            caller.caller.require(Scope::Mailboxes)?;
            let address = mailbox.address.clone().unwrap_or_else(|| user_name.clone());
            let display_name = name.clone().unwrap_or_default();
            Some(NewMailbox { address, display_name, quota_bytes: mailbox.quota_bytes })
        }
        None => None,
    };
    let config = &call.api.storage.config;
    if config.find_dashboard_user(&user_name).await?.is_some() {
        return Err(ApiError::invalid("userName", NAME_EXISTS));
    }

    let mailbox = match new_mailbox {
        Some(new) => Some(mailboxes::checked(&call.api, &caller, new).await?),
        None => None,
    };
    let external_id = request.external_id.as_deref();
    refuse_taken_external_id(&call.api, Some(caller.tenant.id), external_id, None).await?;
    let generated = given.is_none().then(generate_password);
    let account = NewAccount {
        user_name: &user_name,
        password: given.or(generated.as_deref()).unwrap_or_default(),
        role: role.unwrap_or(DashboardRole::Member),
        tenant_id: Some(caller.tenant.id),
        external_id,
        display_name: name.as_deref(),
        scopes: scopes.as_deref(),
        must_change_password: true,
    };
    let user = account.create(config, &*call.api.clock).await;
    let user = user
        .map_err(|error| if error.is_conflict() { ApiError::invalid("userName", NAME_EXISTS) } else { error.into() })?;
    let mut shown = Vec::new();
    if let Some(mailbox) = mailbox {
        let member = MailboxMember {
            mailbox_id: mailbox.id,
            user_id: user.id,
            permission: MailboxPermission::Manage,
            created_at: user.created_at,
        };
        if let Err(error) = mailboxes::add(&call.api, &mailbox, &[], &[member]).await {
            config.delete_dashboard_user(user.id, false).await?;
            return Err(error);
        }

        shown.push(shown_mailbox(&mailbox, MailboxPermission::Manage));
    }

    call.note_object(&user.user_name);
    call.note_detail("role", user.role.name());
    let location = format!("{BASE_PATH}/people/{}", ids::compact(user.id));
    answers::created(&location, &person_answer(&caller, user, shown, generated))
}

async fn change(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let current = changeable(&call, &caller).await?;
    let request: PersonChangeRequest = call.read().await?;
    let mut errors = FieldErrors::default();
    let role = request.role.as_deref().and_then(|role| company_role(role, &mut errors));
    let name = request.name.map(|name| checked_name(name.as_deref(), &mut errors));
    let new_role = role.unwrap_or(current.role);
    let asked = request.scopes.as_ref();
    let scopes = asked.map(|scopes| given_scopes(Some(new_role), scopes.as_deref(), &mut errors));
    if let Some(external_id) = &request.external_id {
        external_ids::check(external_id.as_deref(), &mut errors);
    }

    errors.check()?;
    let after = scopes.as_ref().unwrap_or(&current.scopes);
    refuse_more_rights(&caller, Some(new_role), after.as_deref())?;
    if let Some(Some(external_id)) = &request.external_id {
        let tenant_id = Some(caller.tenant.id);
        refuse_taken_external_id(&call.api, tenant_id, Some(external_id), Some(current.id)).await?;
    }

    let ends_sessions = request.enabled == Some(false) || role.is_some() || scopes.is_some();
    let change = DashboardUserChange {
        enabled: request.enabled,
        role,
        display_name: name,
        scopes,
        external_id: request.external_id,
        keeps_company_admin: true,
        ..DashboardUserChange::default()
    };
    let ended = if ends_sessions { EndedSessions::All } else { EndedSessions::None };
    let changed_meanwhile = "The person was changed by someone else meanwhile. Reload and try again.";
    let user = update(&call.api, current.id, &change, &ended, changed_meanwhile).await.map_err(name_last)?;
    call.note_object(&user.user_name);
    call.note_detail("role", user.role.name());
    call.note_detail("enabled", user.enabled);
    let mailboxes = mailboxes_of(&call, user.id).await?;
    answers::ok(&person_answer(&caller, user, mailboxes, None))
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let user = changeable(&call, &caller).await?;
    refuse_self(&caller, &user, "You cannot remove your own account.")?;
    match call.api.storage.config.delete_dashboard_user(user.id, true).await? {
        DashboardUserRemoval::Removed => {}
        DashboardUserRemoval::NotFound => return Err(unknown_user()),
        DashboardUserRemoval::WouldRemoveLastAdmin => return Err(last_administrator()),
    }

    call.note_object(&user.user_name);
    answers::no_content()
}

async fn reset_password(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let user = changeable(&call, &caller).await?;
    refuse_self(&caller, &user, "Change your own password in your account.")?;
    let request: PasswordResetRequest = call.read().await?;
    let policy = CompanyPolicy::of(&caller.tenant);
    let given = request.password.as_deref();
    if let Some(problem) = given.and_then(|password| policy.password_problem(password).or(password_problem(password))) {
        return Err(ApiError::invalid("password", problem));
    }

    let generated = given.is_none().then(generate_password);
    let hash = hash_of(given.or(generated.as_deref()).unwrap_or_default()).await?;
    let change = DashboardUserChange {
        password_hash: Some(crate::security::passwords::with_change_required(&hash)),
        ..DashboardUserChange::default()
    };
    let user = update(&call.api, user.id, &change, &EndedSessions::All, "The person was changed meanwhile.").await?;
    call.note_object(&user.user_name);
    let mailboxes = mailboxes_of(&call, user.id).await?;
    answers::ok(&person_answer(&caller, user, mailboxes, generated))
}

async fn end_sessions(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let user = changeable(&call, &caller).await?;
    call.api.storage.config.delete_dashboard_sessions_of_user(user.id).await?;
    call.note_object(&user.user_name);
    answers::no_content()
}

async fn remove_second_factors(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let user = changeable(&call, &caller).await?;
    refuse_self(&caller, &user, "Remove your own second steps in your account.")?;
    let config = &call.api.storage.config;
    config.delete_second_factors(user.id).await?;
    config.delete_dashboard_sessions_of_user(user.id).await?;
    call.note_object(&user.user_name);
    answers::no_content()
}

async fn find(call: &Call, caller: &TenantCaller) -> Result<DashboardUser, ApiError> {
    let id = call.path_id("id").ok_or_else(unknown_user)?;
    let user = call.api.storage.config.dashboard_user(id).await?;
    user.filter(|user| user.tenant_id == Some(caller.tenant.id)).ok_or_else(unknown_user)
}

async fn changeable(call: &Call, caller: &TenantCaller) -> Result<DashboardUser, ApiError> {
    let user = find(call, caller).await?;
    if may_change(caller, &user) { Ok(user) } else { Err(ApiError::forbidden(ABOVE_YOU).reason("more_rights")) }
}

pub fn may_change(caller: &TenantCaller, user: &DashboardUser) -> bool {
    if caller.caller.is_admin() || caller.caller.has_every_scope() {
        return true;
    }

    user.role == DashboardRole::Member
        || user.scopes.as_deref().is_some_and(|scopes| has_all(caller, &Scope::of_stored(scopes)))
}

fn has_all(caller: &TenantCaller, scopes: &[Scope]) -> bool {
    scopes.iter().all(|scope| caller.caller.has_scope(*scope))
}

fn refuse_more_rights(
    caller: &TenantCaller,
    role: Option<DashboardRole>,
    scopes: Option<&str>,
) -> Result<(), ApiError> {
    let is_allowed = match (role, scopes) {
        (Some(DashboardRole::Tenant), None) => caller.caller.is_admin() || caller.caller.has_every_scope(),
        (Some(DashboardRole::Tenant), Some(scopes)) => has_all(caller, &Scope::of_stored(scopes)),
        _ => true,
    };
    if is_allowed {
        return Ok(());
    }

    Err(ApiError::forbidden("You can only give rights you have yourself.").reason("more_rights"))
}

fn refuse_self(caller: &TenantCaller, user: &DashboardUser, detail: &'static str) -> Result<(), ApiError> {
    let is_self = caller.caller.session().is_some_and(|session| session.user_id == user.id);
    if is_self { Err(ApiError::conflict(detail).reason("own_account")) } else { Ok(()) }
}

fn company_role(role: &str, errors: &mut FieldErrors) -> Option<DashboardRole> {
    let role = DashboardRole::of_name(role).filter(|role| *role != DashboardRole::Admin);
    if role.is_none() {
        errors.add("role", "Must be \"tenant\" (an administrator of the company) or \"member\".");
    }

    role
}

fn given_scopes(role: Option<DashboardRole>, scopes: Option<&[String]>, errors: &mut FieldErrors) -> Option<String> {
    let scopes = scopes?;
    let known: Vec<Scope> = scopes.iter().filter_map(|name| Scope::of_name(name)).collect();
    if known.len() != scopes.len() || known.is_empty() {
        errors.add("scopes", format!("Use some of: {}. Or null for every right.", Scope::all_names()));
    } else if role == Some(DashboardRole::Member) {
        errors.add("scopes", "Only administrators of the company have rights.");
    }

    Some(Scope::to_stored(&known))
}

fn checked_name(name: Option<&str>, errors: &mut FieldErrors) -> Option<String> {
    let name = name.map(str::trim).filter(|name| !name.is_empty())?;
    if !is_name(name, LONGEST_NAME) {
        errors.add("name", format!("Use at most {LONGEST_NAME} characters without control characters."));
    }

    Some(name.to_owned())
}

fn last_administrator() -> ApiError {
    ApiError::conflict(LAST_ADMINISTRATOR).reason("last_admin")
}

fn name_last(error: ApiError) -> ApiError {
    let is_last = error.extensions.get("reason").is_some_and(|reason| reason == "last_admin");
    if is_last { last_administrator() } else { error }
}

async fn mailboxes_of(call: &Call, user_id: Uuid) -> Result<Vec<PersonMailbox>, ApiError> {
    let memberships = call.api.storage.config.mailboxes_of_user(user_id).await?;
    Ok(memberships.iter().map(|each| shown_mailbox(&each.mailbox, each.permission)).collect())
}

fn shown_mailbox(mailbox: &Mailbox, permission: MailboxPermission) -> PersonMailbox {
    PersonMailbox { id: ids::compact(mailbox.id), address: mailbox.address.clone(), permission: permission.name() }
}

fn person_answer(
    caller: &TenantCaller,
    user: DashboardUser,
    mailboxes: Vec<PersonMailbox>,
    password: Option<String>,
) -> PersonAnswer {
    let is_administrator = user.role == DashboardRole::Tenant;
    let scopes = user.scopes.as_deref().filter(|_| is_administrator);
    PersonAnswer {
        id: ids::compact(user.id),
        may_change: may_change(caller, &user),
        scopes: scopes.map(|scopes| Scope::of_stored(scopes).into_iter().map(Scope::name).collect()),
        user_name: user.user_name,
        name: user.display_name,
        role: user.role.name(),
        enabled: user.enabled,
        has_second_factor: user.has_second_factor,
        external_id: user.external_id,
        created_at: timestamps::iso_milliseconds(user.created_at),
        mailboxes,
        password,
    }
}

pub async fn names_of(api: &Api, tenant: &Tenant) -> Result<HashMap<Uuid, String>, ApiError> {
    let users = api.storage.config.dashboard_users_of_tenant(tenant.id).await?;
    Ok(users.into_iter().map(|user| (user.id, user.display_name.unwrap_or(user.user_name))).collect())
}
