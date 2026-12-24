use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use serde::Deserialize;

use super::Api;
use super::answers::{self, Answer};
use super::authentication::Scope;
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::json::even_null;
use crate::company_policy::{
    CompanyPolicy, DAYS, DangerousFileRule, ForwardingRule, MOST_FILE_TYPES, PASSWORD_LENGTHS,
};

const LONGEST_FILE_TYPE: usize = 20;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PolicyChange {
    requires_second_factor: Option<bool>,
    only_company_sign_in: Option<bool>,
    shortest_password: Option<usize>,
    allows_app_passwords: Option<bool>,
    creates_mailboxes: Option<bool>,
    forwarding: Option<ForwardingRule>,
    dangerous_files: Option<DangerousFileRule>,
    dangerous_file_types: Option<Vec<String>>,
    people_release_mail: Option<bool>,
    marks_external_senders: Option<bool>,
    #[serde(default, deserialize_with = "even_null")]
    keeps_mail_days: Option<Option<u32>>,
    #[serde(default, deserialize_with = "even_null")]
    keeps_discarded_days: Option<Option<u32>>,
    keeps_audit_days: Option<u32>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/policy", get(show).patch(change))
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant_with_any_scope().await?;
    answers::ok(&CompanyPolicy::of(&caller.tenant))
}

async fn change(call: Call) -> Answer {
    let caller = call.tenant_with_any_scope().await?;
    let request: PolicyChange = call.read().await?;
    let changes_sign_in = request.requires_second_factor.is_some()
        || request.only_company_sign_in.is_some()
        || request.shortest_password.is_some()
        || request.allows_app_passwords.is_some()
        || request.creates_mailboxes.is_some();
    let changes_retention = request.keeps_mail_days.is_some()
        || request.keeps_discarded_days.is_some()
        || request.keeps_audit_days.is_some();
    let changes_protection = request.forwarding.is_some()
        || request.dangerous_files.is_some()
        || request.dangerous_file_types.is_some()
        || request.people_release_mail.is_some()
        || request.marks_external_senders.is_some();
    let needed = [
        (changes_sign_in, Scope::People),
        (changes_retention, Scope::Compliance),
        (changes_protection, Scope::Protection),
    ];
    if needed.iter().all(|(is_changed, _)| !is_changed) {
        return Err(ApiError::invalid("$", "Name at least one member to change."));
    }

    for (_, scope) in needed.into_iter().filter(|(is_changed, _)| *is_changed) {
        caller.caller.require(scope)?;
    }

    let before = CompanyPolicy::of(&caller.tenant);
    let mut errors = FieldErrors::default();
    let policy = changed(&before, request, &mut errors);
    errors.check()?;
    if policy.only_company_sign_in && !before.only_company_sign_in {
        let provider = call.api.storage.config.identity_provider(caller.tenant.id).await?;
        if provider.is_none_or(|provider| !provider.enabled) {
            let detail = "Connect the sign-in service of the company first; otherwise nobody could sign in any more.";
            return Err(ApiError::conflict(detail).reason("no_identity_provider"));
        }
    }

    call.api.storage.config.set_tenant_policy(caller.tenant.id, &policy.to_json()).await?;
    call.api.company_changes.note();
    answers::ok(&policy)
}

fn changed(before: &CompanyPolicy, request: PolicyChange, errors: &mut FieldErrors) -> CompanyPolicy {
    if request.shortest_password.is_some_and(|length| !PASSWORD_LENGTHS.contains(&length)) {
        let (shortest, longest) = (PASSWORD_LENGTHS.start(), PASSWORD_LENGTHS.end());
        errors.add("shortestPassword", format!("Must be from {shortest} to {longest}."));
    }

    let days = [
        ("keepsMailDays", request.keeps_mail_days.flatten()),
        ("keepsDiscardedDays", request.keeps_discarded_days.flatten()),
        ("keepsAuditDays", request.keeps_audit_days),
    ];
    for (field, days) in days {
        if days.is_some_and(|days| !DAYS.contains(&days)) {
            errors.add(field, format!("Must be from {} to {} days.", DAYS.start(), DAYS.end()));
        }
    }

    CompanyPolicy {
        requires_second_factor: request.requires_second_factor.unwrap_or(before.requires_second_factor),
        only_company_sign_in: request.only_company_sign_in.unwrap_or(before.only_company_sign_in),
        shortest_password: request.shortest_password.unwrap_or(before.shortest_password),
        allows_app_passwords: request.allows_app_passwords.unwrap_or(before.allows_app_passwords),
        creates_mailboxes: request.creates_mailboxes.unwrap_or(before.creates_mailboxes),
        forwarding: request.forwarding.unwrap_or(before.forwarding),
        dangerous_files: request.dangerous_files.unwrap_or(before.dangerous_files),
        dangerous_file_types: request
            .dangerous_file_types
            .map_or_else(|| before.dangerous_file_types.clone(), |types| checked_types(types, errors)),
        people_release_mail: request.people_release_mail.unwrap_or(before.people_release_mail),
        marks_external_senders: request.marks_external_senders.unwrap_or(before.marks_external_senders),
        keeps_mail_days: request.keeps_mail_days.unwrap_or(before.keeps_mail_days),
        keeps_discarded_days: request.keeps_discarded_days.unwrap_or(before.keeps_discarded_days),
        keeps_audit_days: request.keeps_audit_days.unwrap_or(before.keeps_audit_days),
    }
}

fn checked_types(types: Vec<String>, errors: &mut FieldErrors) -> Vec<String> {
    let mut checked: Vec<String> =
        types.iter().map(|kind| kind.trim().trim_start_matches('.').to_ascii_lowercase()).collect();
    checked.sort_unstable();
    checked.dedup();
    let is_type = |kind: &String| {
        (1..=LONGEST_FILE_TYPE).contains(&kind.len()) && kind.bytes().all(|byte| byte.is_ascii_alphanumeric())
    };
    if checked.len() > MOST_FILE_TYPES || !checked.iter().all(is_type) {
        errors
            .add("dangerousFileTypes", format!("Use at most {MOST_FILE_TYPES} endings such as exe, without the dot."));
    }

    checked
}
