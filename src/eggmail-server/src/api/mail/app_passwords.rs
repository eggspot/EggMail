use eggmail_core::{ids, timestamps};
use eggmail_storage::records::AppPassword;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::answers::{self, Answer, Listing, optional_time};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::text::is_name;
use crate::api::{Api, BASE_PATH};
use crate::company_policy::CompanyPolicy;
use crate::security::app_passwords;

const MAX_PER_PERSON: usize = 20;
const LONGEST_NAME: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewAppPasswordRequest {
    name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppPasswordAnswer {
    id: String,
    name: String,
    created_at: String,
    last_used_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

impl AppPasswordAnswer {
    fn of(password: AppPassword) -> Self {
        Self {
            id: ids::compact(password.id),
            name: password.name,
            created_at: timestamps::iso_milliseconds(password.created_at),
            last_used_at: optional_time(password.last_used_at),
            password: None,
        }
    }
}

pub async fn list(call: Call) -> Answer {
    let person = call.person().await?;
    list_of(&call.api, person.user_id).await
}

pub async fn create(call: Call) -> Answer {
    let person = call.person_signed_in().await?;
    create_for(&call, person.user_id, &format!("{BASE_PATH}/mail/app-passwords")).await
}

pub async fn remove(call: Call) -> Answer {
    let person = call.person().await?;
    remove_of(&call, person.user_id).await
}

pub async fn list_of(api: &Api, user_id: Uuid) -> Answer {
    let passwords = api.storage.config.app_passwords(user_id).await?;
    let items: Vec<_> = passwords.into_iter().map(AppPasswordAnswer::of).collect();
    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn create_for(call: &Call, user_id: Uuid, place: &str) -> Answer {
    let request = call.read::<NewAppPasswordRequest>().await?;
    let name = request.name.unwrap_or_default().trim().to_owned();
    if !is_name(&name, LONGEST_NAME) {
        let problem = format!("Name the app or device it is for: 1 to {LONGEST_NAME} characters.");
        return Err(ApiError::invalid("name", problem));
    }

    let config = &call.api.storage.config;
    let tenant_id = config.dashboard_user(user_id).await?.and_then(|user| user.tenant_id);
    let tenant = match tenant_id {
        Some(id) => config.tenant(id).await?,
        None => None,
    };
    if tenant.is_some_and(|tenant| !CompanyPolicy::of(&tenant).allows_app_passwords) {
        let detail = "Your company does not allow mail programs that sign in with an app password.";
        return Err(ApiError::forbidden(detail).reason("app_passwords_not_allowed"));
    }

    if config.app_passwords(user_id).await?.len() >= MAX_PER_PERSON {
        let detail = format!("There are {MAX_PER_PERSON} app passwords already. Delete one that is no longer used.");
        return Err(ApiError::conflict(detail).reason("too_many_app_passwords"));
    }

    let generated = app_passwords::generate();
    let password = AppPassword {
        id: ids::new_id(),
        user_id,
        name,
        password_hash: generated.digest,
        created_at: call.api.clock.now(),
        last_used_at: None,
    };
    config.add_app_password(&password).await?;
    let location = format!("{place}/{}", ids::compact(password.id));
    answers::created(
        &location,
        &AppPasswordAnswer { password: Some(generated.text), ..AppPasswordAnswer::of(password) },
    )
}

pub async fn remove_of(call: &Call, user_id: Uuid) -> Answer {
    let unknown = || ApiError::not_found("App password not found.");
    let id = call.path_id("passwordId").ok_or_else(unknown)?;
    if !call.api.storage.config.delete_app_password(user_id, id).await? {
        return Err(unknown());
    }

    answers::no_content()
}
