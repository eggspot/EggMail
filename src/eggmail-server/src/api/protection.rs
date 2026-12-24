use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, post};
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    CompanyRule, InboundActionKind, InboundMessage, InboundMessageQuery, RuleDirection, SenderRule,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::answers::{self, Answer, Listing};
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::text::is_name;
use super::{Api, BASE_PATH};
use crate::mail_rules::{CompanyAction, CompanyMailRule};
use crate::protection::quarantine::{HeldFor, HeldNote};

const MOST_RULES: usize = 100;
const MOST_SENDERS: usize = 1000;
const LONGEST_NAME: usize = 100;
const LONGEST_PATTERN: usize = 254;
const DEFAULT_PAGE_SIZE: usize = 50;
const MAX_PAGE_SIZE: usize = 200;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RuleRequest {
    name: String,
    direction: String,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    order: i64,
    rule: CompanyMailRule,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleAnswer {
    id: String,
    name: String,
    direction: &'static str,
    enabled: bool,
    order: i64,
    rule: serde_json::Value,
    changed_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SenderRequest {
    pub sender: String,
    pub is_trusted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SenderAnswer {
    id: String,
    sender: String,
    is_trusted: bool,
    created_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldAnswer {
    id: String,
    received_at: String,
    from: String,
    to: String,
    subject: Option<String>,
    size: i64,
    reason: &'static str,
    detail: Option<String>,
    held_for: HeldFor,
}

impl HeldAnswer {
    pub fn received_at(&self) -> &str {
        &self.received_at
    }
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/mail-rules", get(list_rules).post(add_rule))
        .route("/mail-rules/{id}", get(show_rule).put(change_rule).delete(remove_rule))
        .route("/senders", get(list_senders).post(add_sender))
        .route("/senders/{id}", delete(remove_sender))
        .route("/quarantine", get(list_held))
        .route("/quarantine/{id}", delete(delete_held))
        .route("/quarantine/{id}/release", post(release_held))
        .route("/quarantine/{id}/raw", get(show_raw))
}

fn yes() -> bool {
    true
}

async fn list_rules(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    let rules = call.api.storage.config.company_rules(caller.tenant.id).await?;
    answers::ok(&Listing { items: rules.into_iter().map(rule_answer).collect(), next_cursor: None })
}

async fn show_rule(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    answers::ok(&rule_answer(find_rule(&call, &caller).await?))
}

async fn add_rule(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    let request: RuleRequest = call.read().await?;
    if call.api.storage.config.company_rules(caller.tenant.id).await?.len() >= MOST_RULES {
        return Err(ApiError::conflict(format!("At most {MOST_RULES} rules.")).reason("too_many_rules"));
    }

    let rule = save_rule(&call, &caller, ids::new_id_at(call.api.clock.now()), request).await?;
    let location = format!("{BASE_PATH}/mail-rules/{}", ids::compact(rule.id));
    answers::created(&location, &rule_answer(rule))
}

async fn change_rule(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    let current = find_rule(&call, &caller).await?;
    let request: RuleRequest = call.read().await?;
    answers::ok(&rule_answer(save_rule(&call, &caller, current.id, request).await?))
}

async fn remove_rule(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    let rule = find_rule(&call, &caller).await?;
    call.api.storage.config.delete_company_rule(caller.tenant.id, rule.id).await?;
    call.api.company_changes.note();
    call.note_object(&rule.name);
    answers::no_content()
}

async fn find_rule(call: &Call, caller: &TenantCaller) -> Result<CompanyRule, ApiError> {
    let unknown = || ApiError::not_found("Rule not found.");
    let id = call.path_id("id").ok_or_else(unknown)?;
    call.api.storage.config.company_rule(caller.tenant.id, id).await?.ok_or_else(unknown)
}

async fn save_rule(
    call: &Call,
    caller: &TenantCaller,
    id: Uuid,
    request: RuleRequest,
) -> Result<CompanyRule, ApiError> {
    let mut errors = FieldErrors::default();
    let name = request.name.trim();
    if !is_name(name, LONGEST_NAME) {
        errors.add("name", format!("Use 1 to {LONGEST_NAME} characters without control characters."));
    }

    let direction = RuleDirection::of_name(&request.direction);
    if direction.is_none() {
        errors.add("direction", format!("Must be one of: {}.", RuleDirection::all_names()));
    }

    let is_outgoing = direction == Some(RuleDirection::Outgoing);
    let action_problem = |action: &CompanyAction| match action {
        CompanyAction::Hold | CompanyAction::TreatAsSpam if is_outgoing => {
            Some("Outgoing mail can be refused, but not held or treated as spam.".to_owned())
        }
        _ => action.problem(),
    };
    if let Some(problem) = request.rule.problem(false, action_problem) {
        errors.add("rule", problem);
    }

    errors.check()?;
    let rule = CompanyRule {
        id,
        tenant_id: caller.tenant.id,
        order: request.order,
        name: name.to_owned(),
        enabled: request.enabled,
        direction: direction.unwrap_or(RuleDirection::Incoming),
        rule_json: serde_json::to_string(&request.rule).map_err(ApiError::failed)?,
        changed_at: call.api.clock.now(),
    };
    call.api.storage.config.set_company_rule(&rule).await?;
    call.api.company_changes.note();
    call.note_object(&rule.name);
    Ok(rule)
}

fn rule_answer(rule: CompanyRule) -> RuleAnswer {
    RuleAnswer {
        id: ids::compact(rule.id),
        name: rule.name,
        direction: rule.direction.name(),
        enabled: rule.enabled,
        order: rule.order,
        rule: serde_json::from_str(&rule.rule_json).unwrap_or_default(),
        changed_at: timestamps::iso_milliseconds(rule.changed_at),
    }
}

async fn list_senders(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    senders_of(&call.api, caller.tenant.id, None).await
}

async fn add_sender(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    let answer = save_sender(&call, caller.tenant.id, None).await?;
    call.api.company_changes.note();
    Ok(answer)
}

async fn remove_sender(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    let answer = forget_sender(&call, caller.tenant.id, None, "id").await?;
    call.api.company_changes.note();
    Ok(answer)
}

pub async fn senders_of(api: &Api, tenant_id: Uuid, mailbox_id: Option<Uuid>) -> Answer {
    let rules = api.storage.config.sender_rules(tenant_id, mailbox_id).await?;
    answers::ok(&Listing { items: rules.into_iter().map(sender_answer).collect(), next_cursor: None })
}

pub async fn save_sender(call: &Call, tenant_id: Uuid, mailbox_id: Option<Uuid>) -> Answer {
    let request: SenderRequest = call.read().await?;
    let pattern = request.sender.trim().to_lowercase();
    let pattern = pattern.strip_prefix('@').unwrap_or(&pattern).to_owned();
    let domain = pattern.rsplit('@').next().unwrap_or_default();
    let is_usable = pattern.len() <= LONGEST_PATTERN
        && domain.contains('.')
        && !pattern.starts_with('@')
        && !pattern.chars().any(|character| character.is_whitespace() || character.is_control());
    if !is_usable {
        return Err(ApiError::invalid("sender", "Enter an address or a domain, such as shop.example."));
    }

    let config = &call.api.storage.config;
    if config.sender_rules(tenant_id, mailbox_id).await?.len() >= MOST_SENDERS {
        return Err(ApiError::conflict(format!("At most {MOST_SENDERS} senders.")).reason("too_many_senders"));
    }

    let now = call.api.clock.now();
    let rule = SenderRule {
        id: ids::new_id_at(now),
        tenant_id,
        mailbox_id,
        pattern,
        is_trusted: request.is_trusted,
        created_at: now,
    };
    let rule = config.set_sender_rule(&rule).await?;
    call.note_object(&rule.pattern);
    call.note_detail("isTrusted", rule.is_trusted);
    Ok(answers::json(http::StatusCode::CREATED, &sender_answer(rule)))
}

pub async fn forget_sender(call: &Call, tenant_id: Uuid, mailbox_id: Option<Uuid>, parameter: &str) -> Answer {
    let unknown = || ApiError::not_found("This sender is not on the list.");
    let id = call.path_id(parameter).ok_or_else(unknown)?;
    if !call.api.storage.config.delete_sender_rule(tenant_id, mailbox_id, id).await? {
        return Err(unknown());
    }

    answers::no_content()
}

fn sender_answer(rule: SenderRule) -> SenderAnswer {
    SenderAnswer {
        id: ids::compact(rule.id),
        sender: rule.pattern,
        is_trusted: rule.is_trusted,
        created_at: timestamps::iso_milliseconds(rule.created_at),
    }
}

async fn list_held(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    held_in(&call, caller.tenant.id, None).await
}

pub async fn held_in(call: &Call, tenant_id: Uuid, place_id: Option<Uuid>) -> Answer {
    let mut query = call.query();
    let (limit, cursor) = (query.number("limit", DEFAULT_PAGE_SIZE, 1, MAX_PAGE_SIZE), query.cursor());
    let sender = query.text("from", LONGEST_PATTERN);
    query.check()?;
    answers::ok(&held_page(&call.api, tenant_id, place_id, limit, cursor, sender).await?)
}

pub async fn held_page(
    api: &Api,
    tenant_id: Uuid,
    place_id: Option<Uuid>,
    limit: usize,
    cursor: Option<String>,
    sender: Option<String>,
) -> Result<Listing<HeldAnswer>, ApiError> {
    let filter = InboundMessageQuery {
        action_kind: Some(InboundActionKind::Quarantine),
        route_id: place_id,
        limit,
        cursor,
        sender,
        ..InboundMessageQuery::of_tenant(tenant_id)
    };
    let page = api.storage.inbound.search(&filter).await.map_err(ApiError::of_page)?;
    Ok(Listing { items: page.items.into_iter().filter_map(held_answer).collect(), next_cursor: page.next_cursor })
}

async fn release_held(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    let (message, note) = find_held(&call, caller.tenant.id, "id").await?;
    release(&call, &message, &note).await
}

pub async fn release(call: &Call, message: &InboundMessage, note: &HeldNote) -> Answer {
    let raw = call.api.storage.inbound.raw(message.tenant_id, message.id).await?;
    let raw = raw.ok_or_else(|| ApiError::not_found("The held message is gone."))?;
    let raw = call.api.bodies.read(raw).await?;
    if !call.api.deliveries.release(message, note, raw).await? {
        let detail = "The mailbox or the group this message was for does not exist any more.";
        return Err(ApiError::conflict(detail).reason("place_gone"));
    }

    call.api.storage.inbound.delete(message.tenant_id, message.id).await?;
    note_held(call, message, note);
    answers::no_content()
}

async fn delete_held(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    let (message, note) = find_held(&call, caller.tenant.id, "id").await?;
    discard(&call, &message, &note).await
}

pub async fn discard(call: &Call, message: &InboundMessage, note: &HeldNote) -> Answer {
    call.api.storage.inbound.delete(message.tenant_id, message.id).await?;
    note_held(call, message, note);
    answers::no_content()
}

async fn show_raw(call: Call) -> Answer {
    let caller = call.tenant(Scope::Protection).await?;
    caller.refuse_the_operator()?;
    let (message, _) = find_held(&call, caller.tenant.id, "id").await?;
    let raw = call.api.storage.inbound.raw(message.tenant_id, message.id).await?;
    let raw = raw.ok_or_else(|| ApiError::not_found("The held message is gone."))?;
    let raw = call.api.bodies.read(raw).await?;
    super::downloads::message_file(raw, &ids::compact(message.id))
}

pub async fn find_held(call: &Call, tenant_id: Uuid, parameter: &str) -> Result<(InboundMessage, HeldNote), ApiError> {
    let unknown = || ApiError::not_found("This message is not in quarantine.");
    let id = call.path_id(parameter).ok_or_else(unknown)?;
    let message = call.api.storage.inbound.message(tenant_id, id).await?;
    let message = message.filter(|message| message.action_kind == InboundActionKind::Quarantine);
    let message = message.ok_or_else(unknown)?;
    let note = HeldNote::of(&message).ok_or_else(unknown)?;
    Ok((message, note))
}

fn note_held(call: &Call, message: &InboundMessage, note: &HeldNote) {
    call.note_object(message.subject.as_deref().unwrap_or(&message.envelope_from));
    call.note_detail("from", message.envelope_from.as_str());
    call.note_detail("to", message.envelope_to.as_str());
    call.note_detail("reason", note.because.reason.name());
}

fn held_answer(message: InboundMessage) -> Option<HeldAnswer> {
    let note = HeldNote::of(&message)?;
    Some(HeldAnswer {
        id: ids::compact(message.id),
        received_at: timestamps::iso_milliseconds(message.received_at),
        from: message.envelope_from,
        to: message.envelope_to,
        subject: message.subject,
        size: message.size,
        reason: note.because.reason.name(),
        detail: note.because.detail,
        held_for: note.held_for,
    })
}
