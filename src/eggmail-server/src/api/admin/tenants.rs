use std::collections::HashSet;
use std::sync::Arc;

use axum::Router;
use axum::routing::{get, patch};
use eggmail_core::log::LogLevel;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::Tenant;
use serde::{Deserialize, Serialize};

use crate::api::answers::{self, Answer};
use crate::api::authentication::{AdminScope, Caller};
use crate::api::call::Call;
use crate::api::errors::{ApiError, ErrorCode, FieldErrors};
use crate::api::external_ids;
use crate::api::json::even_null;
use crate::api::text::is_name;
use crate::api::{Api, BASE_PATH, LOG_SOURCE};
use crate::settings::mail::QUOTAS;

const MAX_NAME_CHARS: usize = 80;
const MAX_SLUG_LENGTH: usize = 40;
const START_OF_RANDOM_PART: usize = 24;
const NAME_EXISTS: &str = "A tenant with this name already exists.";
const NAME_REQUIRED: &str = "A name of 1 to 80 characters is required.";
const ACTIVE: &str = "active";
const SUSPENDED: &str = "suspended";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewTenantRequest {
    name: Option<String>,
    external_id: Option<String>,
    quota_bytes: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TenantChangeRequest {
    name: Option<String>,
    status: Option<String>,
    #[serde(default, deserialize_with = "even_null")]
    external_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "even_null")]
    quota_bytes: Option<Option<i64>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TenantStateRequest {
    name: Option<String>,
    status: Option<String>,
    #[serde(default, deserialize_with = "even_null")]
    quota_bytes: Option<Option<i64>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TenantAnswer {
    id: String,
    name: String,
    slug: String,
    status: &'static str,
    external_id: Option<String>,
    created_at: String,
    store_attachments: bool,
    quota_bytes: Option<i64>,
}

struct NewTenant<'a> {
    name: String,
    external_id: Option<&'a str>,
    enabled: bool,
    quota_bytes: Option<i64>,
}

enum Added {
    New(Tenant),
    Existing(Tenant),
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/tenants", get(list).post(create))
        .route("/tenants/{id}", patch(change))
        .route("/tenants/by-external-id/{externalId}", get(show_by_external_id).put(put_by_external_id))
}

async fn list(call: Call) -> Answer {
    call.admin_with(AdminScope::Tenants).await?;
    let tenants = call.api.storage.config.tenants().await?;
    answers::ok(&tenants.iter().map(TenantAnswer::of).collect::<Vec<_>>())
}

async fn create(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Tenants).await?;
    let request = call.read::<NewTenantRequest>().await?;
    let mut errors = FieldErrors::default();
    let name = checked_name(request.name.as_deref(), &mut errors);
    let external_id = request.external_id.as_deref();
    external_ids::check(external_id, &mut errors);
    check_quota(request.quota_bytes, &mut errors);
    errors.check()?;
    let new = NewTenant { name, external_id, enabled: true, quota_bytes: request.quota_bytes };
    let tenant = match external_id {
        None => add_with_unique_name(&call.api, new).await?,
        Some(external_id) => match add(&call.api, external_id, new).await? {
            Added::New(tenant) => tenant,
            Added::Existing(existing) => return Err(external_ids::taken("tenant", existing.id)),
        },
    };
    created(&call.api, &admin, &tenant)
}

async fn show_by_external_id(call: Call) -> Answer {
    call.admin_with(AdminScope::Tenants).await?;
    let external_id = call.path_value(external_ids::FIELD);
    let tenant = call.api.storage.config.tenant_by_external_id(external_id).await?;
    answers::ok(&TenantAnswer::of(&tenant.ok_or_else(unknown_tenant)?))
}

async fn put_by_external_id(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Tenants).await?;
    let request = call.read::<TenantStateRequest>().await?;
    let external_id = call.path_value(external_ids::FIELD);
    let mut errors = FieldErrors::default();
    external_ids::check(Some(external_id), &mut errors);
    let name = checked_name(request.name.as_deref(), &mut errors);
    let enabled = checked_status(request.status.as_deref(), &mut errors);
    check_quota(request.quota_bytes.flatten(), &mut errors);
    errors.check()?;
    let new = NewTenant {
        name: name.clone(),
        external_id: Some(external_id),
        enabled: enabled.unwrap_or(true),
        quota_bytes: request.quota_bytes.flatten(),
    };
    let mut tenant = match add(&call.api, external_id, new).await? {
        Added::New(tenant) => return created(&call.api, &admin, &tenant),
        Added::Existing(tenant) => tenant,
    };
    let before = tenant.clone();
    tenant.name = name;
    tenant.enabled = enabled.unwrap_or(tenant.enabled);
    tenant.quota_bytes = request.quota_bytes.unwrap_or(tenant.quota_bytes);
    if tenant != before {
        save_changed(&call.api, &admin, &tenant).await?;
    }

    answers::ok(&TenantAnswer::of(&tenant))
}

async fn change(call: Call) -> Answer {
    let admin = call.admin_with(AdminScope::Tenants).await?;
    let config = &call.api.storage.config;
    let id = call.path_id("id").ok_or_else(unknown_tenant)?;
    let mut tenant = config.tenant(id).await?.ok_or_else(unknown_tenant)?;
    let request = call.read::<TenantChangeRequest>().await?;
    let mut errors = FieldErrors::default();
    let is_renamed_or_relinked = request.name.is_some() || request.external_id.is_some();
    if let Some(name) = request.name {
        tenant.name = checked_name(Some(&name), &mut errors);
    }

    if let Some(external_id) = request.external_id {
        external_ids::check(external_id.as_deref(), &mut errors);
        tenant.external_id = external_id;
    }

    if let Some(quota_bytes) = request.quota_bytes {
        check_quota(quota_bytes, &mut errors);
        tenant.quota_bytes = quota_bytes;
    }

    tenant.enabled = checked_status(request.status.as_deref(), &mut errors).unwrap_or(tenant.enabled);
    if errors.is_empty() && is_renamed_or_relinked {
        match &tenant.external_id {
            None if is_name_taken(&config.tenants().await?, &tenant) => errors.add("name", NAME_EXISTS),
            None => {}
            Some(external_id) => {
                let owner = config.tenant_by_external_id(external_id).await?;
                if let Some(owner) = owner.filter(|owner| owner.id != id) {
                    return Err(external_ids::taken("tenant", owner.id));
                }
            }
        }
    }

    errors.check()?;
    save_changed(&call.api, &admin, &tenant).await?;
    answers::ok(&TenantAnswer::of(&tenant))
}

fn created(api: &Api, admin: &Caller, tenant: &Tenant) -> Answer {
    note(api, "created", admin, tenant);
    let location = format!("{BASE_PATH}/admin/tenants/{}", ids::compact(tenant.id));
    answers::created(&location, &TenantAnswer::of(tenant))
}

async fn save_changed(api: &Api, admin: &Caller, tenant: &Tenant) -> Result<(), ApiError> {
    api.storage.config.upsert_tenant(tenant).await?;
    note(api, "updated", admin, tenant);
    api.inbound_changes.note();
    Ok(())
}

async fn add_with_unique_name(api: &Api, new: NewTenant<'_>) -> Result<Tenant, ApiError> {
    let config = &api.storage.config;
    let tenants = config.tenants().await?;
    let slug = free_slug(&new.name, &tenants);
    let tenant = Tenant { slug, ..new_tenant(api, new) };
    if is_name_taken(&tenants, &tenant) {
        return Err(ApiError::invalid("name", NAME_EXISTS));
    }

    config
        .upsert_tenant(&tenant)
        .await
        .map_err(|error| if error.is_conflict() { ApiError::invalid("name", NAME_EXISTS) } else { error.into() })?;
    Ok(tenant)
}

async fn add(api: &Api, external_id: &str, new: NewTenant<'_>) -> Result<Added, ApiError> {
    let config = &api.storage.config;
    if let Some(existing) = config.tenant_by_external_id(external_id).await? {
        return Ok(Added::Existing(existing));
    }

    let plain_slug = slug_of(&new.name);
    let is_slug_taken = config.tenant_by_slug(&plain_slug).await?.is_some();
    let tenant = new_tenant(api, new);
    let own_slug = format!("{plain_slug}-{}", &ids::compact(tenant.id)[START_OF_RANDOM_PART..]);
    let with_own_slug = Tenant { slug: own_slug, ..tenant.clone() };
    if is_slug_taken {
        return add_unless_linked(api, with_own_slug).await;
    }

    match add_unless_linked(api, Tenant { slug: plain_slug, ..tenant }).await {
        Err(error) if error.code == ErrorCode::Conflict => add_unless_linked(api, with_own_slug).await,
        added => added,
    }
}

async fn add_unless_linked(api: &Api, tenant: Tenant) -> Result<Added, ApiError> {
    let config = &api.storage.config;
    let Err(error) = config.upsert_tenant(&tenant).await else {
        return Ok(Added::New(tenant));
    };
    let external_id = tenant.external_id.as_deref().filter(|_| error.is_conflict());
    let existing = match external_id {
        Some(external_id) => config.tenant_by_external_id(external_id).await?,
        None => None,
    };
    existing.map(Added::Existing).ok_or_else(|| error.into())
}

fn new_tenant(api: &Api, new: NewTenant<'_>) -> Tenant {
    let created_at = api.clock.now();
    Tenant {
        id: ids::new_id_at(created_at),
        slug: String::new(),
        name: new.name,
        enabled: new.enabled,
        created_at,
        store_attachments: false,
        external_id: new.external_id.map(str::to_owned),
        quota_bytes: new.quota_bytes,
        policy_json: None,
        sending_address_id: None,
    }
}

fn unknown_tenant() -> ApiError {
    ApiError::not_found("Tenant not found.")
}

fn checked_name(name: Option<&str>, errors: &mut FieldErrors) -> String {
    let name = name.unwrap_or_default().trim();
    if !is_name(name, MAX_NAME_CHARS) {
        errors.add("name", NAME_REQUIRED);
    }

    name.to_owned()
}

fn checked_status(status: Option<&str>, errors: &mut FieldErrors) -> Option<bool> {
    match status? {
        ACTIVE => Some(true),
        SUSPENDED => Some(false),
        _ => {
            errors.add("status", "Must be \"active\" or \"suspended\".");
            None
        }
    }
}

fn check_quota(quota_bytes: Option<i64>, errors: &mut FieldErrors) {
    if quota_bytes.is_some_and(|quota_bytes| !QUOTAS.contains(&quota_bytes)) {
        errors.add("quotaBytes", format!("Must be from {} to {}, or null.", QUOTAS.start(), QUOTAS.end()));
    }
}

fn is_name_taken(tenants: &[Tenant], tenant: &Tenant) -> bool {
    let name = tenant.name.to_lowercase();
    let mut others = tenants.iter().filter(|other| other.id != tenant.id && other.external_id.is_none());
    others.any(|other| other.name.to_lowercase() == name)
}

fn note(api: &Api, action: &str, actor: &Caller, tenant: &Tenant) {
    let (id, status) = (ids::compact(tenant.id), status_of(tenant));
    let message = format!("Tenant {action}: actor {}, tenant {id} ({}), {status}", actor.label(), tenant.name);
    api.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
}

fn status_of(tenant: &Tenant) -> &'static str {
    if tenant.enabled { ACTIVE } else { SUSPENDED }
}

fn free_slug(name: &str, tenants: &[Tenant]) -> String {
    let taken: HashSet<&str> = tenants.iter().map(|tenant| tenant.slug.as_str()).collect();
    let slug = slug_of(name);
    if !taken.contains(slug.as_str()) {
        return slug;
    }

    let numbered = |number: usize| format!("{slug}-{number}");
    (2..).map(numbered).find(|slug| !taken.contains(slug.as_str())).unwrap_or(slug)
}

fn slug_of(name: &str) -> String {
    let lower_case = name.to_lowercase();
    let words = lower_case.split(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit());
    let mut slug = words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join("-");
    slug.truncate(MAX_SLUG_LENGTH);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { "tenant".to_owned() } else { slug.to_owned() }
}

impl TenantAnswer {
    fn of(tenant: &Tenant) -> Self {
        Self {
            id: ids::compact(tenant.id),
            name: tenant.name.clone(),
            slug: tenant.slug.clone(),
            status: status_of(tenant),
            external_id: tenant.external_id.clone(),
            created_at: timestamps::iso_milliseconds(tenant.created_at),
            store_attachments: tenant.store_attachments,
            quota_bytes: tenant.quota_bytes,
        }
    }
}
