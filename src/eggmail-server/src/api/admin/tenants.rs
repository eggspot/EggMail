use std::collections::HashSet;
use std::sync::Arc;

use axum::Router;
use axum::routing::{get, patch};
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::Tenant;
use serde::{Deserialize, Serialize};

use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::text::is_name;
use crate::api::{Api, BASE_PATH};

const MAX_NAME_CHARS: usize = 80;
const MAX_SLUG_LENGTH: usize = 40;
const NAME_EXISTS: &str = "A tenant with this name already exists.";
const NAME_REQUIRED: &str = "A name of 1 to 80 characters is required.";
const ACTIVE: &str = "active";
const SUSPENDED: &str = "suspended";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewTenantRequest {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TenantChangeRequest {
    name: Option<String>,
    status: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TenantAnswer {
    id: String,
    name: String,
    slug: String,
    status: &'static str,
    created_at: String,
    store_attachments: bool,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/tenants", get(list).post(create)).route("/tenants/{id}", patch(change))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let tenants = call.api.storage.config.tenants().await?;
    answers::ok(&tenants.iter().map(TenantAnswer::of).collect::<Vec<_>>())
}

async fn create(call: Call) -> Answer {
    call.admin().await?;
    let request = call.read::<NewTenantRequest>().await?;
    let name = usable_name(&request.name.unwrap_or_default()).ok_or_else(|| ApiError::invalid("name", NAME_REQUIRED))?;
    let config = &call.api.storage.config;
    let tenants = config.tenants().await?;
    if tenants.iter().any(|tenant| is_same_name(&tenant.name, &name)) {
        return Err(ApiError::invalid("name", NAME_EXISTS));
    }

    let created_at = call.api.clock.now();
    let tenant = Tenant {
        id: ids::new_id_at(created_at),
        slug: free_slug(&name, &tenants),
        name,
        enabled: true,
        created_at,
        store_attachments: false,
        external_id: None,
    };
    config.upsert_tenant(&tenant).await.map_err(|error| {
        if error.is_conflict() { ApiError::invalid("name", NAME_EXISTS) } else { error.into() }
    })?;
    let location = format!("{BASE_PATH}/admin/tenants/{}", ids::compact(tenant.id));
    answers::created(&location, &TenantAnswer::of(&tenant))
}

async fn change(call: Call) -> Answer {
    call.admin().await?;
    let config = &call.api.storage.config;
    let unknown = || ApiError::not_found("Tenant not found.");
    let id = call.path_id("id").ok_or_else(unknown)?;
    let mut tenant = config.tenant(id).await?.ok_or_else(unknown)?;
    let request = call.read::<TenantChangeRequest>().await?;
    let mut errors = FieldErrors::default();
    if let Some(name) = request.name {
        match usable_name(&name) {
            None => errors.add("name", NAME_REQUIRED),
            Some(name) => {
                let tenants = config.tenants().await?;
                if tenants.iter().any(|other| other.id != id && is_same_name(&other.name, &name)) {
                    errors.add("name", NAME_EXISTS);
                }

                tenant.name = name;
            }
        }
    }

    match request.status.as_deref() {
        None => {}
        Some(ACTIVE) => tenant.enabled = true,
        Some(SUSPENDED) => tenant.enabled = false,
        Some(_) => errors.add("status", "Must be \"active\" or \"suspended\"."),
    }

    errors.check()?;
    config.upsert_tenant(&tenant).await?;
    call.api.inbound_changes.note();
    answers::ok(&TenantAnswer::of(&tenant))
}

fn usable_name(name: &str) -> Option<String> {
    let name = name.trim();
    is_name(name, MAX_NAME_CHARS).then(|| name.to_owned())
}

fn is_same_name(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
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
            status: if tenant.enabled { ACTIVE } else { SUSPENDED },
            created_at: timestamps::iso_milliseconds(tenant.created_at),
            store_attachments: tenant.store_attachments,
        }
    }
}
