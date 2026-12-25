use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::secrets::SecretPurpose;
use eggmail_core::timestamps;
use eggmail_storage::records::IdentityProvider;
use serde::{Deserialize, Serialize};

use super::Api;
use super::answers::{self, Answer};
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::text::is_name;
use crate::company_policy::CompanyPolicy;
use crate::oidc::{CALLBACK_PATH, provider_name_of};
use crate::settings::oidc::is_issuer;

const LONGEST_NAME: usize = 60;
const LONGEST_CLIENT_ID: usize = 500;
const LONGEST_SECRET: usize = 2000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderRequest {
    name: String,
    issuer: String,
    client_id: String,
    client_secret: Option<String>,
    #[serde(default = "yes")]
    links_by_address: bool,
    #[serde(default = "yes")]
    enabled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderAnswer {
    provider: Option<ProviderShown>,
    callback_url: Option<String>,
    login_provider: String,
    scim_url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderShown {
    name: String,
    issuer: String,
    client_id: String,
    has_client_secret: bool,
    links_by_address: bool,
    enabled: bool,
    changed_at: String,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/identity-provider", get(show).put(set).delete(remove))
}

fn yes() -> bool {
    true
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let provider = call.api.storage.config.identity_provider(caller.tenant.id).await?;
    answers::ok(&answer_of(&call.api, caller.tenant.id, provider))
}

async fn set(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    caller.require_every_scope()?;
    let request: ProviderRequest = call.read().await?;
    let config = &call.api.storage.config;
    let before = config.identity_provider(caller.tenant.id).await?;
    let mut errors = FieldErrors::default();
    let (name, issuer, client_id) = (request.name.trim(), request.issuer.trim(), request.client_id.trim());
    if !is_name(name, LONGEST_NAME) {
        errors.add("name", format!("Use 1 to {LONGEST_NAME} characters, such as the name of the company."));
    }

    if !is_issuer(issuer) {
        errors.add("issuer", "Enter the https address of the service, without query or fragment.");
    }

    if !is_name(client_id, LONGEST_CLIENT_ID) {
        errors.add("clientId", "Enter the client id the service gave this server.");
    }

    let secret = request.client_secret.as_deref().filter(|secret| !secret.is_empty());
    if secret.is_some_and(|secret| !is_name(secret, LONGEST_SECRET)) {
        errors.add("clientSecret", "Enter the client secret the service gave this server.");
    }

    errors.check()?;
    if !request.enabled {
        refuse_to_lock_everybody_out(&caller)?;
    }

    if call.api.company_providers.origin().is_none() {
        let detail = "The operator has to set Dashboard:PublicUrl first: the service sends people back to it.";
        return Err(ApiError::conflict(detail).reason("no_public_url"));
    }

    let now = call.api.clock.now();
    let kept_secret = before.as_ref().filter(|before| before.issuer == issuer && before.client_id == client_id);
    let client_secret_protected = match secret {
        Some(secret) => {
            let protected = call.api.secrets.protect(secret.as_bytes(), SecretPurpose::IdentityProvider);
            Some(protected.map_err(ApiError::failed)?)
        }
        None => kept_secret.and_then(|before| before.client_secret_protected.clone()),
    };
    let provider = IdentityProvider {
        tenant_id: caller.tenant.id,
        name: name.to_owned(),
        issuer: issuer.to_owned(),
        client_id: client_id.to_owned(),
        client_secret_protected,
        links_by_address: request.links_by_address,
        enabled: request.enabled,
        created_at: before.map_or(now, |before| before.created_at),
        changed_at: now,
    };
    if provider.enabled {
        let client = call.api.company_providers.connect(provider.clone()).await?;
        if let Some(client) = client
            && let Err(problem) = client.check().await
        {
            return Err(ApiError::invalid("issuer", problem.to_string()));
        }
    }

    config.set_identity_provider(&provider).await?;
    call.note_object(&provider.name);
    answers::ok(&answer_of(&call.api, caller.tenant.id, Some(provider)))
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    caller.require_every_scope()?;
    refuse_to_lock_everybody_out(&caller)?;
    if !call.api.storage.config.delete_identity_provider(caller.tenant.id).await? {
        return Err(ApiError::not_found("No sign-in service is connected."));
    }

    answers::no_content()
}

fn refuse_to_lock_everybody_out(caller: &TenantCaller) -> Result<(), ApiError> {
    if CompanyPolicy::of(&caller.tenant).only_company_sign_in {
        let detail = "People may sign in only with this service. Allow passwords again first.";
        return Err(ApiError::conflict(detail).reason("only_company_sign_in"));
    }

    Ok(())
}

fn answer_of(api: &Api, tenant_id: uuid::Uuid, provider: Option<IdentityProvider>) -> ProviderAnswer {
    let origin = api.company_providers.origin();
    ProviderAnswer {
        provider: provider.map(|provider| ProviderShown {
            name: provider.name,
            issuer: provider.issuer,
            client_id: provider.client_id,
            has_client_secret: provider.client_secret_protected.is_some(),
            links_by_address: provider.links_by_address,
            enabled: provider.enabled,
            changed_at: timestamps::iso_milliseconds(provider.changed_at),
        }),
        callback_url: origin.map(|origin| format!("{origin}{CALLBACK_PATH}")),
        login_provider: provider_name_of(tenant_id),
        scim_url: origin.map(|origin| format!("{origin}/scim/v2")),
    }
}
