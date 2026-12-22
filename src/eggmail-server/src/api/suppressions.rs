use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get};
use eggmail_core::{EmailAddress, timestamps};
use eggmail_storage::records::{Suppression, SuppressionReason};
use percent_encoding::utf8_percent_encode;
use serde::{Deserialize, Serialize};

use super::answers::{self, Answer, Listing, PATH_SEGMENT};
use super::authentication::Scope;
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::text::is_longer_than;
use super::{Api, BASE_PATH};

const MAX_ADDRESS_CHARS: usize = 320;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddRequest {
    address: Option<String>,
    reason: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SuppressionAnswer {
    address: String,
    reason: &'static str,
    created_at: String,
    source: Option<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/suppressions", get(list).post(add)).route("/suppressions/{address}", delete(remove))
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant(Scope::Suppressions).await?;
    let mut query = call.query();
    let (limit, cursor) = (query.number("limit", 50, 1, 500), query.cursor());
    query.check()?;
    let page = call.api.storage.config.suppressions(caller.tenant.id, cursor.as_deref(), limit).await?;
    let items = page.items.into_iter().map(suppression_answer).collect();
    answers::ok(&Listing { items, next_cursor: page.next_cursor })
}

async fn add(call: Call) -> Answer {
    let caller = call.tenant(Scope::Suppressions).await?;
    let request = call.read::<AddRequest>().await?;
    let mut errors = FieldErrors::default();
    let address = request.address.filter(|address| !is_longer_than(address, MAX_ADDRESS_CHARS));
    let address = address.and_then(|address| EmailAddress::parse(address.trim(), true).ok());
    let address = address.filter(|address| !address.is_null());
    if address.is_none() {
        errors.add("address", "Enter a valid email address.");
    }

    let reason = reason_named(request.reason.as_deref().unwrap_or_default());
    if reason.is_none() {
        errors.add("reason", "Reason must be manual, bounce, complaint or unsubscribe.");
    }

    let (Some(address), Some(reason)) = (address, reason) else {
        return Err(errors.into());
    };
    let address = address.to_string().to_lowercase();
    let config = &call.api.storage.config;
    let is_known = config.is_suppressed(caller.tenant.id, &address).await?;
    let suppression = Suppression {
        tenant_id: caller.tenant.id,
        address,
        reason,
        source: Some(format!("api:{}", caller.caller.name)),
        created_at: call.api.clock.now(),
        message_id: None,
    };
    config.add_suppression(&suppression).await?;
    let location =
        format!("{BASE_PATH}/suppressions/{}", utf8_percent_encode(&suppression.address, PATH_SEGMENT));
    let answer = suppression_answer(suppression);
    if is_known { answers::ok(&answer) } else { answers::created(&location, &answer) }
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::Suppressions).await?;
    if call.api.storage.config.remove_suppression(caller.tenant.id, call.path_value("address")).await? {
        return answers::no_content();
    }

    Err(ApiError::not_found("That address is not on the suppression list."))
}

fn suppression_answer(suppression: Suppression) -> SuppressionAnswer {
    SuppressionAnswer {
        address: suppression.address,
        reason: reason_name(suppression.reason),
        created_at: timestamps::iso_milliseconds(suppression.created_at),
        source: suppression.source,
    }
}

fn reason_name(reason: SuppressionReason) -> &'static str {
    match reason {
        SuppressionReason::HardBounce => "bounce",
        SuppressionReason::Complaint | SuppressionReason::Manual | SuppressionReason::Unsubscribe => reason.name(),
    }
}

fn reason_named(name: &str) -> Option<SuppressionReason> {
    if name.is_empty() {
        return Some(SuppressionReason::Manual);
    }

    SuppressionReason::ALL.iter().copied().find(|reason| reason_name(*reason) == name)
}
