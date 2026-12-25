use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use eggmail_core::ids;
use eggmail_storage::records::{PushSubscription, UserPreference};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::api::answers::{self, Answer};
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::sessions::program_of;
use crate::company_policy::{CompanyPolicy, ForwardingRule};
use crate::mailboxes::person_preferences::{FirstWeekday, Notifies, PersonPreferences, ReadReceipts, UNDO_SECONDS};
use crate::web_push::encryption::{AUTH_SECRET_BYTES, CLIENT_KEY_BYTES};

const MOST_BROWSERS: usize = 20;
const LONGEST_ENDPOINT: usize = 2000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreferencesRequest {
    undo_seconds: Option<u32>,
    notifies: Option<Notifies>,
    read_receipts: Option<ReadReceipts>,
    week_starts_on: Option<FirstWeekday>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubscriptionRequest {
    endpoint: String,
    p256dh: String,
    auth: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndpointRequest {
    endpoint: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreferencesAnswer {
    #[serde(flatten)]
    preferences: PersonPreferences,
    company: CompanyAnswer,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CompanyAnswer {
    name: String,
    forwarding: ForwardingRule,
    allows_app_passwords: bool,
    people_release_mail: bool,
}

impl PreferencesAnswer {
    fn new(preferences: PersonPreferences, person: &Person) -> Self {
        let policy = CompanyPolicy::of(&person.tenant);
        let company = CompanyAnswer {
            name: person.tenant.name.clone(),
            forwarding: policy.forwarding,
            allows_app_passwords: policy.allows_app_passwords,
            people_release_mail: policy.people_release_mail,
        };
        Self { preferences, company }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PushKeyAnswer {
    public_key: String,
}

pub async fn preferences(call: Call) -> Answer {
    let person = call.person().await?;
    let stored = call.api.storage.config.user_preference(person.user_id).await?;
    answers::ok(&PreferencesAnswer::new(PersonPreferences::of(stored.as_ref()), &person))
}

pub async fn change_preferences(call: Call) -> Answer {
    let person = call.person().await?;
    let request: PreferencesRequest = call.read().await?;
    if request.undo_seconds.is_some_and(|seconds| !UNDO_SECONDS.contains(&seconds)) {
        let known = UNDO_SECONDS.map(|seconds| seconds.to_string()).join(", ");
        return Err(ApiError::invalid("undoSeconds", format!("Must be one of: {known}.")));
    }

    let config = &call.api.storage.config;
    let current = PersonPreferences::of(config.user_preference(person.user_id).await?.as_ref());
    let preferences = PersonPreferences {
        undo_seconds: request.undo_seconds.unwrap_or(current.undo_seconds),
        notifies: request.notifies.unwrap_or(current.notifies),
        read_receipts: request.read_receipts.unwrap_or(current.read_receipts),
        week_starts_on: request.week_starts_on.unwrap_or(current.week_starts_on),
    };
    let stored = UserPreference {
        user_id: person.user_id,
        value_json: serde_json::to_string(&preferences).map_err(ApiError::failed)?,
        changed_at: call.api.clock.now(),
    };
    config.set_user_preference(&stored).await?;
    answers::ok(&PreferencesAnswer::new(preferences, &person))
}

pub async fn push_key(call: Call) -> Answer {
    call.person().await?;
    answers::ok(&PushKeyAnswer { public_key: call.api.push.public_key() })
}

pub async fn subscribe(call: Call) -> Answer {
    let person = call.person().await?;
    let request: SubscriptionRequest = call.read().await?;
    let mut errors = FieldErrors::default();
    let endpoint = Url::parse(&request.endpoint).ok();
    let is_usable = endpoint.is_some_and(|url| url.scheme() == "https" && url.host_str().is_some());
    if !is_usable || request.endpoint.len() > LONGEST_ENDPOINT {
        errors.add("endpoint", "Must be the https address the browser was given.");
    }

    let mut decoded = |text: &str, length: usize, field: &'static str| {
        let bytes = URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).unwrap_or_default();
        if bytes.len() != length {
            errors.add(field, format!("Must be {length} bytes as base64url."));
        }

        bytes
    };
    let client_key = decoded(&request.p256dh, CLIENT_KEY_BYTES, "p256dh");
    let auth_secret = decoded(&request.auth, AUTH_SECRET_BYTES, "auth");
    errors.check()?;
    let now = call.api.clock.now();
    let subscription = PushSubscription {
        id: ids::new_id_at(now),
        user_id: person.user_id,
        endpoint: request.endpoint,
        client_key,
        auth_secret,
        program: program_of(call.headers()).unwrap_or_default(),
        created_at: now,
    };
    call.api.storage.config.add_push_subscription(&subscription, MOST_BROWSERS).await?;
    answers::no_content()
}

pub async fn unsubscribe(call: Call) -> Answer {
    let person = call.person().await?;
    let request: EndpointRequest = call.read().await?;
    call.api.storage.config.delete_push_endpoint(person.user_id, &request.endpoint).await?;
    answers::no_content()
}
