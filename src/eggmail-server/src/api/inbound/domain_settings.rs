use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{Domain, DomainStatus, InboundCeilings, InboundDmarcAction, InboundDomainSettings};
use eggmail_storage::rules::inbound_routing::{InboundLimits, validate_settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::WarningAnswer;
use crate::api::Api;
use crate::api::answers::{self, Answer};
use crate::api::authentication::Scope;
use crate::api::call::Call;
use crate::api::domains::find;
use crate::api::errors::{ApiError, ErrorCode, FieldErrors};
use crate::api::json::even_null;
use crate::domains::checker::RecordStatus;
use crate::domains::names::lower_case_name;
use crate::domains::records::{MX_PREFERENCE, record_key};
use crate::inbound::options::ceilings_of;

const KEPT_FOREVER: WarningAnswer = WarningAnswer {
    code: "retention_unlimited",
    message: "Received mail is kept forever: nothing is deleted automatically, so the database grows without bound.",
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChangeRequest {
    enabled: Option<bool>,
    dmarc_action: Option<String>,
    #[serde(default, deserialize_with = "even_null")]
    max_message_bytes: Option<Value>,
    #[serde(default, deserialize_with = "even_null")]
    max_messages_per_minute: Option<Value>,
    #[serde(default, deserialize_with = "even_null")]
    max_messages_per_minute_per_remote: Option<Value>,
    #[serde(default, deserialize_with = "even_null")]
    max_stored_bytes: Option<Value>,
    #[serde(default, deserialize_with = "even_null")]
    retention_days: Option<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsAnswer {
    domain_id: String,
    enabled: bool,
    dmarc_action: &'static str,
    max_message_bytes: Option<i64>,
    max_messages_per_minute: Option<i64>,
    max_messages_per_minute_per_remote: Option<i64>,
    max_stored_bytes: Option<i64>,
    retention_days: Option<i64>,
    updated_at: Option<String>,
    effective: LimitsAnswer,
    mx: MailExchangerAnswer,
    #[serde(skip_serializing_if = "Option::is_none")]
    warnings: Option<[WarningAnswer; 1]>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LimitsAnswer {
    max_message_bytes: i64,
    max_messages_per_minute: i64,
    max_messages_per_minute_per_remote: i64,
    max_stored_bytes: i64,
    retention_days: i64,
}

#[derive(Serialize)]
struct MailExchangerAnswer {
    host: Option<String>,
    priority: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'static str>,
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new().route("/domains/{id}/inbound", get(show).patch(change))
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let domain = find(&call, &caller).await?;
    let stored = call.api.storage.config.inbound_settings(domain.id).await?;
    let updated_at = stored.as_ref().map(|settings| timestamps::iso_milliseconds(settings.updated_at));
    let settings =
        stored.unwrap_or_else(|| InboundDomainSettings::disabled(domain.id, domain.tenant_id, call.api.clock.now()));
    answers::ok(&settings_answer(&call.api, &domain, &settings, updated_at).await?)
}

async fn change(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundWrite).await?;
    let domain = find(&call, &caller).await?;
    let request = call.read::<ChangeRequest>().await?;
    let config = &call.api.storage.config;
    let now = call.api.clock.now();
    let stored = config.inbound_settings(domain.id).await?;
    let mut settings = stored.unwrap_or_else(|| InboundDomainSettings::disabled(domain.id, domain.tenant_id, now));
    let was_enabled = settings.enabled;
    apply(request, &mut settings, &ceilings(&call.api))?;
    settings.updated_at = now;
    if settings.enabled && !was_enabled {
        check_may_receive(&call.api, &domain).await?;
    }

    config
        .upsert_inbound_settings(&settings)
        .await
        .map_err(|error| if error.is_conflict() { ApiError::not_found("Domain not found.") } else { error.into() })?;
    call.api.inbound_changes.note();
    let updated_at = timestamps::iso_milliseconds(settings.updated_at);
    answers::ok(&settings_answer(&call.api, &domain, &settings, Some(updated_at)).await?)
}

fn apply(
    request: ChangeRequest,
    settings: &mut InboundDomainSettings,
    ceilings: &InboundCeilings,
) -> Result<(), ApiError> {
    let mut errors = FieldErrors::default();
    settings.enabled = request.enabled.unwrap_or(settings.enabled);
    if let Some(name) = request.dmarc_action {
        match InboundDmarcAction::of_name(&name) {
            Some(action) => settings.dmarc_action = action,
            None => {
                let known = InboundDmarcAction::all_names();
                errors.add("dmarcAction", format!("Must be one of: {known}."));
            }
        }
    }

    let numbers = [
        ("maxMessageBytes", request.max_message_bytes, &mut settings.max_message_bytes),
        ("maxMessagesPerMinute", request.max_messages_per_minute, &mut settings.max_messages_per_minute),
        (
            "maxMessagesPerMinutePerRemote",
            request.max_messages_per_minute_per_remote,
            &mut settings.max_messages_per_minute_per_remote,
        ),
        ("maxStoredBytes", request.max_stored_bytes, &mut settings.max_stored_bytes),
        ("retentionDays", request.retention_days, &mut settings.retention_days),
    ];
    let mut changed_fields = Vec::new();
    for (field, asked, current) in numbers {
        let Some(asked) = asked else {
            continue;
        };
        changed_fields.push(field);
        match asked {
            Value::Null => *current = None,
            Value::Number(number) if number.is_i64() => *current = number.as_i64(),
            _ => errors.add(field, "Must be a whole number or null."),
        }
    }

    errors.check_so_far()?;
    for problem in validate_settings(settings, Some(ceilings), Some(&changed_fields)) {
        errors.add(problem.field, problem.message);
    }

    errors.check()
}

async fn check_may_receive(api: &Api, domain: &Domain) -> Result<(), ApiError> {
    if !matches!(domain.status, DomainStatus::Verified | DomainStatus::TemporaryFailure) {
        let detail = "The domain must be verified before it can receive mail.";
        return Err(ApiError::new(ErrorCode::DomainNotVerified, detail).reason("inbound_domain_not_verified"));
    }

    let name = lower_case_name(&domain.name);
    let is_name = |host: &str| lower_case_name(host) == name;
    let is_bounce_domain = api.settings().delivery.bounce_domain.as_deref().is_some_and(is_name);
    let receives_bounces = is_bounce_domain || {
        let domains = api.storage.config.domains(None).await?;
        domains.iter().filter_map(|domain| domain.return_path_host.as_deref()).any(is_name)
    };
    if receives_bounces {
        let problem = "This name only receives signed bounces (the bounce domain or a return-path host); it cannot \
                       receive other mail.";
        return Err(ApiError::invalid("enabled", problem));
    }

    Ok(())
}

fn ceilings(api: &Api) -> InboundCeilings {
    let settings = api.settings();
    let max_retention_days = api.storage.options().inbound.max_retention_days;
    ceilings_of(&settings.inbound, settings.smtp.max_message_size, max_retention_days.into())
}

async fn settings_answer(
    api: &Api,
    domain: &Domain,
    settings: &InboundDomainSettings,
    updated_at: Option<String>,
) -> Result<SettingsAnswer, ApiError> {
    let server_retention_days = api.storage.options().inbound.retention_days;
    let limits = InboundLimits::new(settings, &ceilings(api), server_retention_days.into());
    let host = api.verification.registrar().options.server.clone();
    let status = if settings.enabled && host.is_some() {
        let last_check = api.verification.last_check(domain.id).await?;
        let finding = last_check.and_then(|mut check| check.findings.remove(&record_key("MX", &domain.name)));
        Some(finding.map_or(RecordStatus::Pending, |finding| finding.status).name())
    } else {
        None
    };
    Ok(SettingsAnswer {
        domain_id: ids::compact(domain.id),
        enabled: settings.enabled,
        dmarc_action: settings.dmarc_action.name(),
        max_message_bytes: settings.max_message_bytes,
        max_messages_per_minute: settings.max_messages_per_minute,
        max_messages_per_minute_per_remote: settings.max_messages_per_minute_per_remote,
        max_stored_bytes: settings.max_stored_bytes,
        retention_days: settings.retention_days,
        updated_at,
        effective: LimitsAnswer {
            max_message_bytes: limits.max_message_bytes,
            max_messages_per_minute: limits.max_messages_per_minute,
            max_messages_per_minute_per_remote: limits.max_messages_per_minute_per_remote,
            max_stored_bytes: limits.max_stored_bytes,
            retention_days: limits.retention_days,
        },
        mx: MailExchangerAnswer { host, priority: MX_PREFERENCE, status },
        warnings: (limits.retention_days == 0).then_some([KEPT_FOREVER]),
    })
}
