use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::ids;
use eggmail_core::log::LogLevel;
use eggmail_storage::records::{TlsPolicy, TlsPolicyLevel};
use serde::{Deserialize, Serialize};

use super::Routing;
use super::patterns::{EVERY_DOMAIN, do_overlap, normalize_pattern, suffix_of};
use crate::api::answers::{self, Answer};
use crate::api::authentication::Caller;
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::{Api, BASE_PATH, LOG_SOURCE};

const MAX_POLICIES: usize = 500;
const MAX_ROUTES_NAMED: usize = 3;
const PATTERN: &str = "domainPattern";
const PATTERN_EXISTS: &str = "A policy for this pattern already exists.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PolicyRequest {
    domain_pattern: Option<String>,
    level: Option<String>,
    acknowledge_insecure: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PolicyAnswer {
    id: String,
    domain_pattern: String,
    level: &'static str,
    warnings: Vec<String>,
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/tls-policies", get(list).post(create))
        .route("/tls-policies/{id}", get(show).patch(change).delete(remove))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let routing = Routing::load(&call.api).await?;
    answers::ok(&routing.policies.iter().map(|policy| PolicyAnswer::of(policy, &routing)).collect::<Vec<_>>())
}

async fn show(call: Call) -> Answer {
    call.admin().await?;
    let routing = Routing::load(&call.api).await?;
    answers::ok(&PolicyAnswer::of(&find(&call, &routing)?, &routing))
}

async fn create(call: Call) -> Answer {
    let admin = call.admin().await?;
    let request = call.read::<PolicyRequest>().await?;
    let policies = Routing::load(&call.api).await?.policies;
    let mut errors = FieldErrors::default();
    if policies.len() >= MAX_POLICIES {
        errors.add(PATTERN, format!("At most {MAX_POLICIES} TLS policies."));
    }

    let domain_pattern = usable_pattern(request.domain_pattern.as_deref().unwrap_or_default(), &policies, &mut errors);
    let level = level_named(request.level.as_deref().unwrap_or_default(), &mut errors);
    let policy = TlsPolicy { id: ids::new_id_at(call.api.clock.now()), domain_pattern, level };
    require_acknowledgement(&policy, &request, &mut errors);
    errors.check()?;
    save(&call.api, &policy).await?;
    note_change(&call.api, &admin, "created", &policy);
    let location = format!("{BASE_PATH}/admin/tls-policies/{}", ids::compact(policy.id));
    answers::created(&location, &PolicyAnswer::of(&policy, &Routing::load(&call.api).await?))
}

async fn change(call: Call) -> Answer {
    let admin = call.admin().await?;
    let mut routing = Routing::load(&call.api).await?;
    let mut policy = find(&call, &routing)?;
    let request = call.read::<PolicyRequest>().await?;
    let mut errors = FieldErrors::default();
    if let Some(pattern) = &request.domain_pattern {
        routing.policies.retain(|other| other.id != policy.id);
        policy.domain_pattern = usable_pattern(pattern, &routing.policies, &mut errors);
    }

    if let Some(level) = &request.level {
        policy.level = level_named(level, &mut errors);
    }

    if request.domain_pattern.is_some() || request.level.is_some() {
        require_acknowledgement(&policy, &request, &mut errors);
    }

    errors.check()?;
    save(&call.api, &policy).await?;
    note_change(&call.api, &admin, "updated", &policy);
    answers::ok(&PolicyAnswer::of(&policy, &Routing::load(&call.api).await?))
}

async fn remove(call: Call) -> Answer {
    let admin = call.admin().await?;
    let policy = find(&call, &Routing::load(&call.api).await?)?;
    call.api.storage.config.delete_tls_policy(policy.id).await?;
    note_change(&call.api, &admin, "deleted", &policy);
    answers::no_content()
}

fn find(call: &Call, routing: &Routing) -> Result<TlsPolicy, ApiError> {
    let id = call.path_id("id");
    let policy = routing.policies.iter().find(|policy| Some(policy.id) == id);
    policy.cloned().ok_or_else(|| ApiError::not_found("TLS policy not found."))
}

async fn save(api: &Api, policy: &TlsPolicy) -> Result<(), ApiError> {
    api.storage
        .config
        .upsert_tls_policy(policy)
        .await
        .map_err(|error| if error.is_conflict() { ApiError::invalid(PATTERN, PATTERN_EXISTS) } else { error.into() })
}

fn usable_pattern(text: &str, others: &[TlsPolicy], errors: &mut FieldErrors) -> String {
    let Some(pattern) = normalize_pattern(text) else {
        let problem = "Use a domain name, \"*.suffix\" for every subdomain at any depth (not the domain itself), or \
                       \"*\" for every destination.";
        errors.add(PATTERN, problem);
        return String::new();
    };
    if others.iter().any(|policy| policy.domain_pattern == pattern) {
        errors.add(PATTERN, PATTERN_EXISTS);
    }

    pattern
}

fn level_named(name: &str, errors: &mut FieldErrors) -> TlsPolicyLevel {
    TlsPolicyLevel::of_name(&name.trim().to_ascii_lowercase()).unwrap_or_else(|| {
        errors.add("level", format!("Must be one of: {}.", TlsPolicyLevel::all_names()));
        TlsPolicyLevel::May
    })
}

fn require_acknowledgement(policy: &TlsPolicy, request: &PolicyRequest, errors: &mut FieldErrors) {
    let turns_all_tls_off = policy.domain_pattern == EVERY_DOMAIN && policy.level == TlsPolicyLevel::None;
    if turns_all_tls_off && request.acknowledge_insecure != Some(true) {
        let problem = "Level none for \"*\" turns TLS off for every destination and skips MTA-STS and DANE: set \
                       acknowledgeInsecure to true if that is meant.";
        errors.add("acknowledgeInsecure", problem);
    }
}

fn note_change(api: &Api, actor: &Caller, action: &str, policy: &TlsPolicy) {
    let is_removed = action == "deleted";
    let turns_tls_off = policy.level == TlsPolicyLevel::None && !is_removed;
    let level = if turns_tls_off { LogLevel::Warning } else { LogLevel::Information };
    let message = format!(
        "TLS policy {} ({}) {action} by {}: level {}",
        policy.domain_pattern,
        ids::compact(policy.id),
        actor.name,
        policy.level.name()
    );
    api.log.write(level, LOG_SOURCE, &message, None);
    (api.refresh_routes)();
}

impl PolicyAnswer {
    fn of(policy: &TlsPolicy, routing: &Routing) -> Self {
        Self {
            id: ids::compact(policy.id),
            domain_pattern: policy.domain_pattern.clone(),
            level: policy.level.name(),
            warnings: warnings_about(policy, routing),
        }
    }
}

fn warnings_about(policy: &TlsPolicy, routing: &Routing) -> Vec<String> {
    let mut warnings = Vec::new();
    let pattern = &policy.domain_pattern;
    let is_for_all = pattern == EVERY_DOMAIN;
    match policy.level {
        TlsPolicyLevel::None => warnings.push(
            "Level none turns TLS off for these destinations and MTA-STS and DANE are not consulted: mail can go in \
             plaintext even where the destination publishes an enforcing policy."
                .to_owned(),
        ),
        TlsPolicyLevel::Verify if is_for_all => warnings.push(
            "Applies to every destination: mail to servers without STARTTLS or without a valid certificate for their \
             MX name is deferred and eventually bounces."
                .to_owned(),
        ),
        TlsPolicyLevel::Encrypt if is_for_all => warnings.push(
            "Applies to every destination: mail to servers without STARTTLS is deferred and eventually bounces."
                .to_owned(),
        ),
        _ => {}
    }

    if let Some(suffix) = suffix_of(pattern)
        && routing.policies.iter().all(|other| other.domain_pattern != suffix)
    {
        warnings.push(format!(
            "{pattern} covers the subdomains of {suffix} only, not {suffix} itself, which has no policy of its own; \
             add one for it too."
        ));
    }

    if is_strict(policy) {
        let carries_some = |domains: &[String]| domains.iter().any(|domain| do_overlap(domain, pattern));
        let routes = routing.routes.iter().filter(|route| route.enabled && carries_some(&route.domains));
        warnings.extend(routes.take(MAX_ROUTES_NAMED).map(|route| {
            format!(
                "The relay route {} carries mail for some of these destinations: this level applies to direct delivery \
                 only, not to the hop to the relay.",
                route.name
            )
        }));
    }

    warnings
}

pub(crate) fn is_strict(policy: &TlsPolicy) -> bool {
    matches!(policy.level, TlsPolicyLevel::Encrypt | TlsPolicyLevel::Verify)
}
