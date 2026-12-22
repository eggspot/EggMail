use std::collections::HashSet;
use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::{EmailAddress, ids, timestamps};
use eggmail_storage::ConflictReason;
use eggmail_storage::records::{
    Domain, DomainStatus, InboundActionKind, InboundMatchKind, InboundRoute, InboundWebhookFormat,
};
use eggmail_storage::rules::inbound_routing::{
    MAX_ROUTES_PER_DOMAIN, forward_target_domains, is_postmaster, match_route, validate_route,
};
use serde::{Deserialize, Serialize};

use super::WarningAnswer;
use crate::api::answers::{self, Answer};
use crate::api::authentication::{Scope, TenantCaller};
use crate::api::call::Call;
use crate::api::domains::find;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::json::Id;
use crate::api::text::is_longer_than;
use crate::api::{Api, BASE_PATH};
use crate::domains::checker::RecordStatus;
use crate::domains::dkim_keys::plan_records;
use crate::domains::records::RecordPurpose;

const DEFAULT_ORDER: i64 = 100;
const MAX_ORDER: i64 = 1_000_000;
const MAX_PROBED_ADDRESS_CHARS: usize = 320;
const NO_SUCH_ENDPOINT: &str = "No such webhook endpoint.";
const ACTIONS_OF_ROUTES: [InboundActionKind; 4] = [
    InboundActionKind::Webhook,
    InboundActionKind::Forward,
    InboundActionKind::Store,
    InboundActionKind::Discard,
];
const SPF_NOT_OK: WarningAnswer = WarningAnswer {
    code: "spf_not_ok",
    message: "The SPF record of this domain is not as expected. A forwarded message has this domain in its envelope, \
              so the next receiver's SPF check will not pass without it.",
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RouteRequest {
    name: Option<String>,
    order: Option<i64>,
    enabled: Option<bool>,
    #[serde(rename = "match")]
    matching: Option<MatchRequest>,
    action: Option<ActionRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MatchRequest {
    kind: Option<String>,
    local_part: Option<String>,
    plus_addressing: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActionRequest {
    kind: Option<String>,
    webhook_endpoint_id: Option<Id>,
    webhook_format: Option<String>,
    forward_to: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RouteAnswer {
    id: String,
    domain_id: String,
    name: String,
    order: i64,
    enabled: bool,
    #[serde(rename = "match")]
    matching: MatchAnswer,
    action: ActionAnswer,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    warnings: Option<[WarningAnswer; 1]>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MatchAnswer {
    kind: &'static str,
    local_part: Option<String>,
    plus_addressing: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionAnswer {
    kind: &'static str,
    webhook_endpoint_id: Option<String>,
    webhook_format: Option<&'static str>,
    forward_to: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProbeAnswer {
    address: String,
    domain_enabled: bool,
    route: Option<RouteAnswer>,
    reply: &'static str,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/domains/{id}/inbound/routes", get(list).post(create))
        .route("/domains/{id}/inbound/routes/match", get(probe))
        .route("/domains/{id}/inbound/routes/{route_id}", get(show).patch(change).delete(remove))
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let domain = find(&call, &caller).await?;
    let routes = call.api.storage.config.inbound_routes(domain.id).await?;
    answers::ok(&routes.into_iter().map(route_answer).collect::<Vec<_>>())
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let domain = find(&call, &caller).await?;
    answers::ok(&route_answer(find_route(&call, &domain).await?))
}

async fn create(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundWrite).await?;
    let domain = find(&call, &caller).await?;
    let request = call.read::<RouteRequest>().await?;
    let mut errors = FieldErrors::default();
    for (field, is_missing) in [("match", request.matching.is_none()), ("action", request.action.is_none())] {
        if is_missing {
            errors.add(field, "Required.");
        }
    }

    errors.check()?;
    let limit = call.api.limits().max_inbound_routes_per_domain.min(MAX_ROUTES_PER_DOMAIN);
    if call.api.storage.config.inbound_routes(domain.id).await?.len() >= limit {
        let detail = format!("At most {limit} routes per domain.");
        return Err(ApiError::conflict(detail).reason("route_limit").with("limit", limit));
    }

    let now = call.api.clock.now();
    let mut route = InboundRoute {
        id: ids::new_id_at(now),
        tenant_id: domain.tenant_id,
        domain_id: domain.id,
        name: String::new(),
        order: DEFAULT_ORDER,
        enabled: true,
        match_kind: InboundMatchKind::CatchAll,
        local_part: None,
        plus_addressing: false,
        action_kind: InboundActionKind::Store,
        webhook_endpoint_id: None,
        webhook_format: InboundWebhookFormat::Json,
        forward_to: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    apply(&call.api, &caller, &domain, request, &mut route).await?;
    save(&call.api, &route).await?;
    let (domain_id, route_id) = (ids::compact(domain.id), ids::compact(route.id));
    let location = format!("{BASE_PATH}/domains/{domain_id}/inbound/routes/{route_id}");
    answers::created(&location, &answer_with_warnings(&call.api, &domain, route).await?)
}

async fn change(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundWrite).await?;
    let domain = find(&call, &caller).await?;
    let mut route = find_route(&call, &domain).await?;
    let request = call.read::<RouteRequest>().await?;
    apply(&call.api, &caller, &domain, request, &mut route).await?;
    route.updated_at = call.api.clock.now();
    save(&call.api, &route).await?;
    answers::ok(&answer_with_warnings(&call.api, &domain, route).await?)
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundWrite).await?;
    let domain = find(&call, &caller).await?;
    let route = find_route(&call, &domain).await?;
    if !call.api.storage.config.delete_inbound_route(domain.tenant_id, route.id).await? {
        return Err(unknown_route());
    }

    call.api.inbound_changes.note();
    answers::no_content()
}

async fn probe(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let domain = find(&call, &caller).await?;
    let query = call.query();
    let text = query.value("address").unwrap_or_default();
    let address = EmailAddress::parse(text.trim(), true).ok();
    let is_here = |address: &EmailAddress| {
        !address.is_null()
            && !is_longer_than(text, MAX_PROBED_ADDRESS_CHARS)
            && address.domain().eq_ignore_ascii_case(&domain.name)
    };
    let address = address.filter(is_here);
    let address = address.ok_or_else(|| ApiError::invalid("address", "Must be an address at this domain."))?;
    let config = &call.api.storage.config;
    let is_enabled = config.inbound_settings(domain.id).await?.is_some_and(|settings| settings.enabled);
    let is_verified = matches!(domain.status, DomainStatus::Verified | DomainStatus::TemporaryFailure);
    let (route, reply) = if !is_enabled {
        (None, "550 5.7.1")
    } else if !is_verified || !caller.tenant.enabled {
        (None, "450 4.2.1")
    } else {
        let routes = config.inbound_routes(domain.id).await?;
        let route = match_route(&routes, address.local_part()).cloned();
        let is_accepted = route.is_some() || is_postmaster(address.local_part());
        (route, if is_accepted { "250" } else { "550 5.1.1" })
    };
    answers::ok(&ProbeAnswer {
        address: address.to_string().to_lowercase(),
        domain_enabled: is_enabled,
        route: route.map(route_answer),
        reply,
    })
}

async fn find_route(call: &Call, domain: &Domain) -> Result<InboundRoute, ApiError> {
    let id = call.path_id("route_id").ok_or_else(unknown_route)?;
    let route = call.api.storage.config.inbound_route(domain.tenant_id, id).await?;
    route.filter(|route| route.domain_id == domain.id).ok_or_else(unknown_route)
}

fn unknown_route() -> ApiError {
    ApiError::not_found("Route not found.")
}

async fn save(api: &Api, route: &InboundRoute) -> Result<(), ApiError> {
    api.storage.config.upsert_inbound_route(route).await.map_err(|error| match error.conflict_reason() {
        Some(ConflictReason::WebhookEndpointMissing) => {
            ApiError::invalid("action.webhookEndpointId", NO_SUCH_ENDPOINT)
        }
        _ if error.is_conflict() => ApiError::not_found("Domain not found."),
        _ => error.into(),
    })?;
    api.inbound_changes.note();
    Ok(())
}

async fn apply(
    api: &Api,
    caller: &TenantCaller,
    domain: &Domain,
    request: RouteRequest,
    route: &mut InboundRoute,
) -> Result<(), ApiError> {
    let mut errors = FieldErrors::default();
    let changes_action = request.action.is_some();
    if let Some(name) = request.name {
        name.trim().clone_into(&mut route.name);
    }

    route.enabled = request.enabled.unwrap_or(route.enabled);
    route.order = request.order.unwrap_or(route.order);
    if !(0..=MAX_ORDER).contains(&route.order) {
        errors.add("order", format!("Must be between 0 and {MAX_ORDER}."));
    }

    if let Some(matching) = request.matching {
        apply_match(matching, route, &mut errors);
    }

    if let Some(action) = request.action {
        apply_action(action, route, &mut errors);
    }

    errors.check_so_far()?;
    let is_forward = route.action_kind == InboundActionKind::Forward;
    if is_forward && changes_action && !caller.caller.has_scope(Scope::Send) {
        let scope = Scope::Send.name();
        return Err(ApiError::forbidden(format!(
            "A forward route also needs the '{scope}' scope: it sends the mail it receives to the addresses it names."
        )));
    }

    let local_targets = if is_forward { local_target_domains(api, route).await? } else { HashSet::new() };
    for problem in validate_route(route, Some(&domain.name), Some(&local_targets)) {
        errors.add(field_of_request(&problem.field), problem.message);
    }

    errors.check_so_far()?;
    if let Some(endpoint_id) = route.webhook_endpoint_id.filter(|_| changes_action) {
        let endpoint = api.storage.config.webhook_endpoint(endpoint_id).await?;
        if endpoint.is_none_or(|endpoint| endpoint.tenant_id != domain.tenant_id) {
            errors.add("action.webhookEndpointId", NO_SUCH_ENDPOINT);
        }
    }

    errors.check()
}

fn apply_match(request: MatchRequest, route: &mut InboundRoute, errors: &mut FieldErrors) {
    let kind = request.kind.as_deref();
    match kind.map(InboundMatchKind::of_name) {
        None => errors.add("match.kind", "Required."),
        Some(None) => errors.add("match.kind", "Must be one of: catch_all, address, wildcard."),
        Some(Some(kind)) => route.match_kind = kind,
    }

    route.local_part = request.local_part;
    route.plus_addressing = request.plus_addressing.unwrap_or_default();
}

fn apply_action(request: ActionRequest, route: &mut InboundRoute, errors: &mut FieldErrors) {
    let kind_named = |name: &str| ACTIONS_OF_ROUTES.into_iter().find(|kind| kind.name() == name);
    match request.kind.as_deref().map(kind_named) {
        None => errors.add("action.kind", "Required."),
        Some(None) => errors.add("action.kind", "Must be one of: webhook, forward, store, discard."),
        Some(Some(kind)) => route.action_kind = kind,
    }

    match request.webhook_format.as_deref().map(InboundWebhookFormat::of_name) {
        None => route.webhook_format = InboundWebhookFormat::Json,
        Some(None) => errors.add("action.webhookFormat", "Must be one of: json, raw_mime."),
        Some(Some(format)) => route.webhook_format = format,
    }

    route.webhook_endpoint_id = request.webhook_endpoint_id.map(|Id(id)| id);
    route.forward_to = request.forward_to.unwrap_or_default();
}

fn field_of_request(field: &str) -> String {
    let member = match field {
        "matchKind" => return "match.kind".to_owned(),
        "action" => return "action.kind".to_owned(),
        "localPart" | "plusAddressing" => "match.",
        "webhookEndpointId" | "webhookFormat" => "action.",
        _ if field.starts_with("forwardTo") => "action.",
        _ => "",
    };
    format!("{member}{field}")
}

async fn local_target_domains(api: &Api, route: &InboundRoute) -> Result<HashSet<String>, ApiError> {
    let config = &api.storage.config;
    let mut local = HashSet::new();
    for target in forward_target_domains(route) {
        let Some(domain) = config.find_domain(&target).await? else {
            continue;
        };
        if config.inbound_settings(domain.id).await?.is_some_and(|settings| settings.enabled) {
            local.insert(target);
        }
    }

    Ok(local)
}

async fn answer_with_warnings(api: &Api, domain: &Domain, route: InboundRoute) -> Result<RouteAnswer, ApiError> {
    let lacks_spf = route.action_kind == InboundActionKind::Forward && !has_correct_spf(api, domain).await?;
    Ok(RouteAnswer { warnings: lacks_spf.then_some([SPF_NOT_OK]), ..route_answer(route) })
}

async fn has_correct_spf(api: &Api, domain: &Domain) -> Result<bool, ApiError> {
    let options = &api.verification.registrar().options;
    let keys = api.storage.config.dkim_keys(domain.id).await?;
    let plan = plan_records(domain, &keys, api.clock.now(), options, false);
    let Some(spf) = plan.into_iter().find(|record| record.purpose == RecordPurpose::Spf) else {
        return Ok(true);
    };
    let last_check = api.verification.last_check(domain.id).await?;
    let finding = last_check.and_then(|mut check| check.findings.remove(&spf.key()));
    Ok(finding.is_some_and(|finding| finding.status == RecordStatus::Correct))
}

fn route_answer(route: InboundRoute) -> RouteAnswer {
    let calls_webhook = route.action_kind == InboundActionKind::Webhook;
    RouteAnswer {
        id: ids::compact(route.id),
        domain_id: ids::compact(route.domain_id),
        name: route.name,
        order: route.order,
        enabled: route.enabled,
        matching: MatchAnswer {
            kind: route.match_kind.name(),
            local_part: route.local_part,
            plus_addressing: route.plus_addressing,
        },
        action: ActionAnswer {
            kind: route.action_kind.name(),
            webhook_endpoint_id: answers::optional_id(route.webhook_endpoint_id),
            webhook_format: calls_webhook.then(|| route.webhook_format.name()),
            forward_to: route.forward_to,
        },
        created_at: timestamps::iso_milliseconds(route.created_at),
        updated_at: timestamps::iso_milliseconds(route.updated_at),
        warnings: None,
    }
}
