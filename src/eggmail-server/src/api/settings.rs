use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_storage::options::{HistoryMode, SqliteSyncMode};
use eggmail_storage::records::{Setting, Tenant};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Api;
use super::answers::{self, Answer};
use super::authentication::{Caller, Scope};
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::json::Members;
use super::text::is_longer_than;
use crate::sending_limits::{PER_DAY_KEY, PER_HOUR_KEY};
use crate::submission::attachment_choice::SETTING_KEY as STORE_ATTACHMENTS;
use crate::webhook_networks::{self, SETTING_KEY as WEBHOOK_NETWORKS};

const MAX_NETWORKS_CHARS: usize = 1000;
const LARGEST_NUMBER: i64 = i32::MAX as i64;
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
const LIFETIME_IN_DAYS: &str = "Queue:MaxLifetimeDays";
const LIFETIME: &str = "Queue:MaxLifetime";
const LOCKED: &str = "This setting is locked by the deployment configuration.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Networks,
    Flag,
    Number { min: i64, max: i64 },
    Choice(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangedBy {
    Anyone,
    Administrators,
    Deployment,
}

#[derive(Debug, Clone, Copy)]
struct Definition {
    key: &'static str,
    kind: Kind,
    description: &'static str,
    changed_by: ChangedBy,
}

const ANY_NUMBER: Kind = Kind::Number { min: 0, max: LARGEST_NUMBER };
const LIMIT: Kind = Kind::Number { min: 0, max: i64::MAX };

const fn open(key: &'static str, kind: Kind, description: &'static str) -> Definition {
    Definition { key, kind, description, changed_by: ChangedBy::Anyone }
}

const fn fixed(key: &'static str, kind: Kind, description: &'static str) -> Definition {
    Definition { key, kind, description, changed_by: ChangedBy::Deployment }
}

const fn for_administrators(key: &'static str, kind: Kind, description: &'static str) -> Definition {
    Definition { key, kind, description, changed_by: ChangedBy::Administrators }
}

const TENANT_SETTINGS: [Definition; 5] = [
    open(
        STORE_ATTACHMENTS,
        Kind::Flag,
        "Keep the raw message with its attachments after delivery so the message can be resent. Until you set it, the \
         operator's default applies; stored attachments use disk space. Needs the operator's \
         Content:AllowAttachmentStorage switch.",
    ),
    for_administrators(
        WEBHOOK_NETWORKS,
        Kind::Networks,
        "Comma separated networks (CIDR) your webhooks may call although they are internal addresses (SSRF allowlist). \
         Only an administrator can change this.",
    ),
    fixed("Smtp:MaxRecipients", ANY_NUMBER, "Maximum recipients per message (fixed by the operator)."),
    for_administrators(
        PER_HOUR_KEY,
        LIMIT,
        "Most messages this tenant may send per UTC hour (0 or unset: the operator's default). Only an administrator \
         can change this.",
    ),
    for_administrators(
        PER_DAY_KEY,
        LIMIT,
        "Most messages this tenant may send per UTC day (0 or unset: the operator's default). Only an administrator \
         can change this.",
    ),
];

const GLOBAL_SETTINGS: [Definition; 21] = [
    open(
        "History:Mode",
        Kind::Choice(&["StatsOnly", "Full"]),
        "How much per-message history is recorded.",
    ),
    open("Retention:MetadataDays", ANY_NUMBER, "Days to keep message events. 0 keeps them forever."),
    open(
        "Webhooks:OutboxRetentionDays",
        ANY_NUMBER,
        "Days to keep finished webhook deliveries. 0 keeps them forever.",
    ),
    open("Webhooks:AttemptLogDays", ANY_NUMBER, "Days to keep the webhook attempt log. 0 keeps it forever."),
    open("Stats:HourlyRetentionDays", ANY_NUMBER, "Days to keep hourly statistics. 0 keeps them forever."),
    open("Stats:DailyRetentionDays", ANY_NUMBER, "Days to keep daily statistics. 0 keeps them forever."),
    open("Retention:UsageDays", ANY_NUMBER, "Days to keep the storage used per day. 0 keeps it forever."),
    open(
        "Content:RetentionDays",
        Kind::Number { min: 6, max: 30 },
        "Days message content is kept (6 to 30; there is no unlimited value).",
    ),
    open(
        STORE_ATTACHMENTS,
        Kind::Flag,
        "Default for storing attachments of sent messages (a tenant or a send can override it).",
    ),
    open(
        "Content:AllowAttachmentStorage",
        Kind::Flag,
        "Master switch: without it no attachment is ever stored.",
    ),
    open(
        LIFETIME_IN_DAYS,
        Kind::Number { min: 1, max: 30 },
        "Days a message may stay queued before it expires.",
    ),
    fixed("Smtp:MaxMessageSize", LIMIT, "Maximum message size in bytes (fixed by the deployment)."),
    fixed("Smtp:MaxRecipients", ANY_NUMBER, "Maximum recipients per message (fixed by the deployment)."),
    open("Sending:GlobalPerHour", LIMIT, "Most messages the whole server sends per UTC hour (0 = unlimited)."),
    open("Sending:GlobalPerDay", LIMIT, "Most messages the whole server sends per UTC day (0 = unlimited)."),
    open("Sending:TenantPerHour", LIMIT, "Default cap per tenant and UTC hour (0 = unlimited)."),
    open("Sending:TenantPerDay", LIMIT, "Default cap per tenant and UTC day (0 = unlimited)."),
    open("Sending:DomainPerHour", LIMIT, "Default cap per sending domain and UTC hour (0 = unlimited)."),
    open("Sending:DomainPerDay", LIMIT, "Default cap per sending domain and UTC day (0 = unlimited)."),
    open(
        "Sending:WarmupEnabled",
        Kind::Flag,
        "Limit each new sending domain by the warm-up ramp (50, 100, 200 ... messages per day).",
    ),
    fixed(
        "Sqlite:SyncMode",
        Kind::Choice(&["Off", "Normal", "Full"]),
        "SQLite synchronous mode of the data files (fixed by the deployment).",
    ),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeRequest {
    values: Option<Members<Value>>,
}

#[derive(Serialize)]
struct SettingsAnswer {
    items: Vec<SettingAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingAnswer {
    key: &'static str,
    value: Value,
    #[serde(rename = "type")]
    value_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    options: Option<&'static [&'static str]>,
    description: &'static str,
    locked: bool,
    requires_restart: bool,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/settings", get(show_own).put(change_own))
}

pub fn global_routes() -> Router<Arc<Api>> {
    Router::new().route("/settings", get(show_global).put(change_global))
}

async fn show_own(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    answers::ok(&tenant_settings(&call.api, &caller.caller, &caller.tenant).await?)
}

async fn change_own(call: Call) -> Answer {
    let caller = call.tenant_with_any_scope().await?;
    if caller.caller.session().is_none() {
        return Err(ApiError::forbidden("Settings can only be changed from a dashboard session."));
    }

    let problem_of = |definition: &Definition| {
        let is_for_administrators = definition.changed_by == ChangedBy::Administrators;
        if is_for_administrators && !caller.caller.is_admin() {
            Some("Only an administrator can change this setting.")
        } else {
            is_locked_for_tenants(&call.api, definition).then_some(LOCKED)
        }
    };
    let values = checked_values(read_values(&call).await?, &TENANT_SETTINGS, problem_of)?;
    let mut tenant = caller.tenant.clone();
    for (definition, value) in values {
        save(&call.api, definition, Some(&tenant), &value).await?;
        match definition.key {
            STORE_ATTACHMENTS => {
                tenant.store_attachments = value == Value::Bool(true);
                call.api.content_setting_changes.note();
            }
            WEBHOOK_NETWORKS => call.api.webhook_networks.note_change(),
            _ => {}
        }
    }

    if tenant != caller.tenant {
        call.api.storage.config.upsert_tenant(&tenant).await?;
    }

    answers::ok(&tenant_settings(&call.api, &caller.caller, &tenant).await?)
}

async fn show_global(call: Call) -> Answer {
    call.admin().await?;
    answers::ok(&global_settings(&call.api).await?)
}

async fn change_global(call: Call) -> Answer {
    call.admin().await?;
    let problem_of = |definition: &Definition| is_locked(&call.api, definition).then_some(LOCKED);
    for (definition, value) in checked_values(read_values(&call).await?, &GLOBAL_SETTINGS, problem_of)? {
        save(&call.api, definition, None, &value).await?;
    }

    answers::ok(&global_settings(&call.api).await?)
}

async fn read_values(call: &Call) -> Result<Vec<(String, Value)>, ApiError> {
    let values = call.read::<ChangeRequest>().await?.values;
    let missing = || ApiError::invalid("values", "An object of setting values is required.");
    values.map(|Members(values)| values).ok_or_else(missing)
}

fn checked_values(
    values: Vec<(String, Value)>,
    definitions: &'static [Definition],
    problem_of: impl Fn(&Definition) -> Option<&'static str>,
) -> Result<Vec<(&'static Definition, Value)>, ApiError> {
    let mut errors = FieldErrors::default();
    let mut checked = Vec::with_capacity(values.len());
    for (key, value) in values {
        let Some(definition) = definitions.iter().find(|definition| definition.key == key) else {
            errors.add(key, "Unknown setting.");
            continue;
        };
        match problem_of(definition).map(str::to_owned).or_else(|| definition.problem_with(&value)) {
            Some(problem) => errors.add(key, problem),
            None => checked.push((definition, value)),
        }
    }

    errors.check()?;
    Ok(checked)
}

async fn save(api: &Api, definition: &Definition, tenant: Option<&Tenant>, value: &Value) -> Result<(), ApiError> {
    let setting = Setting {
        key: definition.key.to_owned(),
        tenant_id: tenant.map(|tenant| tenant.id),
        value_json: value.to_string(),
        updated_at: api.clock.now(),
    };
    Ok(api.storage.config.set_setting(&setting).await?)
}

async fn tenant_settings(api: &Api, caller: &Caller, tenant: &Tenant) -> Result<SettingsAnswer, ApiError> {
    let stored = api.storage.config.settings(Some(tenant.id)).await?;
    let content = &api.storage.options().content;
    let items = TENANT_SETTINGS.iter().map(|definition| {
        let own = stored_value(&stored, definition.key);
        let value = match definition.key {
            STORE_ATTACHMENTS => own
                .filter(Value::is_boolean)
                .unwrap_or_else(|| Value::from(tenant.store_attachments || content.store_attachments)),
            "Smtp:MaxRecipients" => Value::from(api.settings().smtp.max_recipients),
            _ => own.unwrap_or_else(|| Value::from("")),
        };
        let is_for_others = definition.changed_by == ChangedBy::Administrators && !caller.is_admin();
        definition.answer(value, is_for_others || is_locked_for_tenants(api, definition), false)
    });
    Ok(SettingsAnswer { items: items.collect() })
}

async fn global_settings(api: &Api) -> Result<SettingsAnswer, ApiError> {
    let stored = api.storage.config.settings(None).await?;
    let items = GLOBAL_SETTINGS.iter().map(|definition| {
        let is_locked = is_locked(api, definition);
        let stored = stored_value(&stored, definition.key).filter(|_| !is_locked);
        let value = stored.unwrap_or_else(|| effective_value(api, definition.key));
        definition.answer(value, is_locked, definition.changed_by != ChangedBy::Deployment)
    });
    Ok(SettingsAnswer { items: items.collect() })
}

fn is_locked(api: &Api, definition: &Definition) -> bool {
    let configured_as = if definition.key == LIFETIME_IN_DAYS { LIFETIME } else { definition.key };
    definition.changed_by == ChangedBy::Deployment
        || api.services.settings.is_locked(definition.key)
        || api.services.settings.is_locked(configured_as)
}

fn is_locked_for_tenants(api: &Api, definition: &Definition) -> bool {
    match definition.key {
        STORE_ATTACHMENTS => !api.storage.options().content.allow_attachment_storage,
        _ => is_locked(api, definition),
    }
}

fn stored_value(stored: &[Setting], key: &str) -> Option<Value> {
    let setting = stored.iter().find(|setting| setting.key.eq_ignore_ascii_case(key))?;
    serde_json::from_str(&setting.value_json).ok()
}

fn effective_value(api: &Api, key: &str) -> Value {
    let (settings, storage) = (api.settings(), api.storage.options());
    let (retention, content, sending) = (&storage.retention, &storage.content, &settings.sending);
    let limit = |limit: Option<i64>| Value::from(limit.unwrap_or_default());
    match key {
        "History:Mode" => Value::from(match storage.history.mode {
            HistoryMode::Full => "Full",
            HistoryMode::StatsOnly => "StatsOnly",
        }),
        "Retention:MetadataDays" => Value::from(retention.metadata_days),
        "Webhooks:OutboxRetentionDays" => Value::from(retention.webhook_outbox_days),
        "Webhooks:AttemptLogDays" => Value::from(retention.webhook_attempt_log_days),
        "Stats:HourlyRetentionDays" => Value::from(retention.stats_hourly_days),
        "Stats:DailyRetentionDays" => Value::from(retention.stats_daily_days),
        "Retention:UsageDays" => Value::from(retention.usage_days),
        "Content:RetentionDays" => Value::from(content.retention_days),
        "Content:AllowAttachmentStorage" => Value::from(content.allow_attachment_storage),
        STORE_ATTACHMENTS => Value::from(content.store_attachments),
        LIFETIME_IN_DAYS => Value::from(storage.queue.max_lifetime.as_secs() / SECONDS_PER_DAY),
        "Smtp:MaxMessageSize" => Value::from(settings.smtp.max_message_size),
        "Smtp:MaxRecipients" => Value::from(settings.smtp.max_recipients),
        "Sending:GlobalPerHour" => limit(sending.global.per_hour),
        "Sending:GlobalPerDay" => limit(sending.global.per_day),
        "Sending:TenantPerHour" => limit(sending.tenant.per_hour),
        "Sending:TenantPerDay" => limit(sending.tenant.per_day),
        "Sending:DomainPerHour" => limit(sending.sending_domain.per_hour),
        "Sending:DomainPerDay" => limit(sending.sending_domain.per_day),
        "Sending:WarmupEnabled" => Value::from(sending.warm_up_enabled),
        "Sqlite:SyncMode" => Value::from(match storage.sqlite.sync_mode {
            SqliteSyncMode::Off => "Off",
            SqliteSyncMode::Normal => "Normal",
            SqliteSyncMode::Full => "Full",
        }),
        _ => Value::Null,
    }
}

impl Definition {
    fn problem_with(&self, value: &Value) -> Option<String> {
        match self.kind {
            Kind::Flag => (!value.is_boolean()).then(|| "Must be true or false.".to_owned()),
            Kind::Number { min, max } => {
                let is_usable = value.as_i64().is_some_and(|number| (min..=max).contains(&number));
                let has_upper_bound = max != LARGEST_NUMBER && max != i64::MAX;
                (!is_usable).then(|| {
                    if has_upper_bound {
                        format!("Enter a whole number from {min} to {max}.")
                    } else {
                        format!("Enter a whole number, {min} or greater.")
                    }
                })
            }
            Kind::Choice(options) => {
                let is_known = value.as_str().is_some_and(|text| options.contains(&text));
                (!is_known).then(|| format!("Must be one of: {}.", options.join(", ")))
            }
            Kind::Networks => match value.as_str() {
                Some(text) if !is_longer_than(text, MAX_NETWORKS_CHARS) => webhook_networks::parse(text).err(),
                _ => Some(format!("Must be a text of at most {MAX_NETWORKS_CHARS} characters.")),
            },
        }
    }

    fn answer(&self, value: Value, locked: bool, requires_restart: bool) -> SettingAnswer {
        let (value_type, options) = match self.kind {
            Kind::Networks => ("string", None),
            Kind::Flag => ("boolean", None),
            Kind::Number { .. } => ("number", None),
            Kind::Choice(options) => ("enum", Some(options)),
        };
        SettingAnswer {
            key: self.key,
            value,
            value_type,
            options,
            description: self.description,
            locked,
            requires_restart,
        }
    }
}
