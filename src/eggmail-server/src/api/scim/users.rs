use axum::response::Response;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    DashboardRole, DashboardUser, DashboardUserChange, DashboardUserRemoval, DashboardUserUpdate, EndedSessions,
    MailboxMember, MailboxPermission,
};
use http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::patch::{Change, PatchRequest, flag, text};
use super::{Asked, ScimAnswer, ScimError, USER, answer, checked_external_id, location, note};
use crate::api::authentication::{Scope, TenantCaller};
use crate::api::call::Call;
use crate::api::mailboxes::{self, NewMailbox, split_address};
use crate::api::people::may_change;
use crate::company_policy::CompanyPolicy;
use crate::security::dashboard_accounts::{NewAccount, generate_password, user_name_problem};

const LONGEST_NAME: usize = 200;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct UserResource {
    user_name: Option<String>,
    external_id: Option<String>,
    display_name: Option<String>,
    name: Option<NameResource>,
    active: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct NameResource {
    formatted: Option<String>,
    given_name: Option<String>,
    family_name: Option<String>,
}

impl UserResource {
    fn shown_name(&self) -> Option<String> {
        let name = self.name.as_ref();
        let whole = self.display_name.clone().or_else(|| name.and_then(|name| name.formatted.clone()));
        let parts = name.map(|name| {
            [&name.given_name, &name.family_name].into_iter().flatten().cloned().collect::<Vec<_>>().join(" ")
        });
        whole.or(parts).and_then(|name| storable_name(&name))
    }
}

pub(super) async fn list(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let asked = Asked::of(&call)?;
    let mut users = call.api.storage.config.dashboard_users_of_tenant(caller.tenant.id).await?;
    if let Some((attribute, value)) = &asked.filter {
        match attribute.as_str() {
            "username" | "emails.value" | "emails" => users.retain(|user| user.user_name == value.to_lowercase()),
            "externalid" => users.retain(|user| user.external_id.as_ref() == Some(value)),
            "id" => users.retain(|user| ids::compact(user.id) == *value),
            _ => return Err(ScimError::invalid(format!("Users cannot be found by '{attribute}'."))),
        }
    }

    Ok(asked.page(users.iter().map(|user| resource(&call, user)).collect()))
}

pub(super) async fn show(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let user = find(&call, &caller).await?;
    Ok(answer(StatusCode::OK, &resource(&call, &user)))
}

pub(super) async fn create(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let request: UserResource = call.read().await?;
    let user_name = request.user_name.as_deref().unwrap_or_default().trim().to_lowercase();
    if let Some(problem) = user_name_problem(&user_name) {
        return Err(ScimError::invalid(problem));
    }

    let external_id = checked_external_id(request.external_id.clone())?;
    let config = &call.api.storage.config;
    let taken = || ScimError::taken(format!("{user_name} exists already."));
    if config.find_dashboard_user(&user_name).await?.is_some() {
        return Err(taken());
    }

    let name = request.shown_name();
    let mailbox = new_mailbox(&call, &caller, &user_name, name.as_deref()).await?;
    let password = generate_password();
    let account = NewAccount {
        user_name: &user_name,
        password: &password,
        role: DashboardRole::Member,
        tenant_id: Some(caller.tenant.id),
        external_id: external_id.as_deref(),
        display_name: name.as_deref(),
        scopes: None,
        must_change_password: false,
    };
    let created = account.create(config, &*call.api.clock).await;
    let mut user = created.map_err(|error| if error.is_conflict() { taken() } else { ScimError::from(error) })?;
    if let Some(mailbox) = mailbox {
        let member = MailboxMember {
            mailbox_id: mailbox.id,
            user_id: user.id,
            permission: MailboxPermission::Manage,
            created_at: user.created_at,
        };
        if let Err(error) = mailboxes::add(&call.api, &mailbox, &[], &[member]).await {
            config.delete_dashboard_user(user.id, false).await?;
            return Err(error.into());
        }
    }

    if request.active.as_ref().and_then(flag) == Some(false) {
        let change = DashboardUserChange { enabled: Some(false), ..DashboardUserChange::default() };
        user = update(&call, &user, &change).await?;
    }

    note(&call, &caller, "people.add", "person", ids::compact(user.id), &user.user_name).await;
    Ok(answer(StatusCode::CREATED, &resource(&call, &user)))
}

pub(super) async fn replace(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let user = changeable(&call, &caller).await?;
    let request: UserResource = call.read().await?;
    let change = DashboardUserChange {
        user_name: checked_user_name(request.user_name.as_deref())?,
        external_id: Some(checked_external_id(request.external_id.clone())?),
        display_name: Some(request.shown_name()),
        enabled: request.active.as_ref().and_then(flag),
        ..DashboardUserChange::default()
    };
    save(&call, &caller, &user, change).await
}

pub(super) async fn patch(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let user = changeable(&call, &caller).await?;
    let request: PatchRequest = call.read().await?;
    let mut change = DashboardUserChange::default();
    let (mut given, mut family) = (None, None);
    for (kind, path, value) in request.changes()? {
        let value = if kind == Change::Remove { Value::Null } else { value };
        match path.trim_start_matches(&format!("{}:", USER.to_lowercase())) {
            "active" => change.enabled = flag(&value).or(change.enabled),
            "username" => change.user_name = checked_user_name(value.as_str())?,
            "externalid" => change.external_id = Some(checked_external_id(text(&value))?),
            "displayname" | "name.formatted" => {
                change.display_name = Some(text(&value).and_then(|name| storable_name(&name)));
            }
            "name.givenname" => given = text(&value),
            "name.familyname" => family = text(&value),
            _ => {}
        }
    }

    if change.display_name.is_none() && (given.is_some() || family.is_some()) {
        let parts: Vec<String> = [given, family].into_iter().flatten().collect();
        change.display_name = Some(storable_name(&parts.join(" ")));
    }

    save(&call, &caller, &user, change).await
}

pub(super) async fn remove(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let user = changeable(&call, &caller).await?;
    match call.api.storage.config.delete_dashboard_user(user.id, true).await? {
        DashboardUserRemoval::Removed => {}
        DashboardUserRemoval::NotFound => return Err(ScimError::not_found()),
        DashboardUserRemoval::WouldRemoveLastAdmin => return Err(last_administrator()),
    }

    note(&call, &caller, "people.remove", "person", ids::compact(user.id), &user.user_name).await;
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    Ok(response)
}

async fn save(call: &Call, caller: &TenantCaller, user: &DashboardUser, change: DashboardUserChange) -> ScimAnswer {
    if let Some(name) = change.user_name.as_ref().filter(|name| **name != user.user_name)
        && call.api.storage.config.find_dashboard_user(name).await?.is_some()
    {
        return Err(ScimError::taken(format!("{name} exists already.")));
    }

    let user = update(call, user, &change).await?;
    note(call, caller, "people.change", "person", ids::compact(user.id), &user.user_name).await;
    Ok(answer(StatusCode::OK, &resource(call, &user)))
}

async fn update(call: &Call, user: &DashboardUser, change: &DashboardUserChange) -> Result<DashboardUser, ScimError> {
    let change = DashboardUserChange { keeps_company_admin: true, ..change.clone() };
    let ended = if change.enabled == Some(false) { EndedSessions::All } else { EndedSessions::None };
    let updated = call.api.storage.config.update_dashboard_user(user.id, &change, &ended).await;
    let updated = updated.map_err(|error| {
        if error.is_conflict() { ScimError::taken("The name or the external id is taken.") } else { error.into() }
    })?;
    match updated {
        DashboardUserUpdate::Applied(user) => Ok(user),
        DashboardUserUpdate::NotFound | DashboardUserUpdate::ChangedMeanwhile => Err(ScimError::not_found()),
        DashboardUserUpdate::WouldRemoveLastAdmin => Err(last_administrator()),
    }
}

async fn new_mailbox(
    call: &Call,
    caller: &TenantCaller,
    user_name: &str,
    name: Option<&str>,
) -> Result<Option<eggmail_storage::records::Mailbox>, ScimError> {
    let Some((_, domain)) = split_address(user_name).filter(|_| CompanyPolicy::of(&caller.tenant).creates_mailboxes)
    else {
        return Ok(None);
    };
    let config = &call.api.storage.config;
    let is_own = config.find_domain(&domain).await?.is_some_and(|domain| domain.tenant_id == caller.tenant.id);
    if !is_own || config.mailbox_by_address(user_name).await?.is_some() {
        return Ok(None);
    }

    let new = NewMailbox {
        address: user_name.to_owned(),
        display_name: name.unwrap_or_default().to_owned(),
        quota_bytes: None,
    };
    Ok(Some(mailboxes::checked(&call.api, caller, new).await?))
}

fn storable_name(name: &str) -> Option<String> {
    let visible = name.trim().chars().filter(|character| !character.is_control());
    let name: String = visible.take(LONGEST_NAME).collect();
    (!name.is_empty()).then_some(name)
}

fn checked_user_name(name: Option<&str>) -> Result<Option<String>, ScimError> {
    let Some(name) = name.map(|name| name.trim().to_lowercase()) else {
        return Ok(None);
    };
    match user_name_problem(&name) {
        Some(problem) => Err(ScimError::invalid(problem)),
        None => Ok(Some(name)),
    }
}

async fn find(call: &Call, caller: &TenantCaller) -> Result<DashboardUser, ScimError> {
    let id = call.path_id("id").ok_or_else(ScimError::not_found)?;
    let user = call.api.storage.config.dashboard_user(id).await?;
    user.filter(|user| user.tenant_id == Some(caller.tenant.id)).ok_or_else(ScimError::not_found)
}

async fn changeable(call: &Call, caller: &TenantCaller) -> Result<DashboardUser, ScimError> {
    let user = find(call, caller).await?;
    if may_change(caller, &user) {
        return Ok(user);
    }

    let detail = "This person administers the company; change them in the dashboard.";
    Err(ScimError::new(StatusCode::FORBIDDEN, detail))
}

fn last_administrator() -> ScimError {
    ScimError::new(StatusCode::CONFLICT, "This is the only administrator of the company.")
}

fn resource(call: &Call, user: &DashboardUser) -> Value {
    let id = ids::compact(user.id);
    let has_address = user.user_name.contains('@');
    json!({
        "schemas": [USER],
        "id": id,
        "externalId": user.external_id,
        "userName": user.user_name,
        "displayName": user.display_name,
        "name": { "formatted": user.display_name },
        "active": user.enabled,
        "emails": if has_address { json!([{ "value": user.user_name, "primary": true, "type": "work" }]) } else { json!([]) },
        "meta": {
            "resourceType": "User",
            "created": timestamps::iso_milliseconds(user.created_at),
            "location": location(call, &format!("Users/{id}")),
        },
    })
}
