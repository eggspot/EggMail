use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, post, put};
use eggmail_core::log::LogLevel;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    DashboardUser, Domain, Mailbox, MailboxAddress, MailboxMember, MailboxPermission, MailboxQuery, MailboxStatus,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::answers::{self, Answer, Listing, optional_time};
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::external_ids;
use super::json::even_null;
use super::query::parse_id;
use super::text::is_name;
use super::{Api, BASE_PATH, LOG_SOURCE};
use crate::domains::names;
use crate::mailboxes::RESTORABLE_FOR;
use crate::settings::mail::{DAILY_SEND_LIMITS, QUOTAS};

const MAX_ALIASES: usize = 50;
const MAX_MEMBERS: usize = 200;
const MAX_DISPLAY_NAME_CHARS: usize = 200;
const LOCAL_PART_LENGTHS: RangeInclusive<usize> = 1..=64;
const LONGEST_ADDRESS: usize = 254;
const DEFAULT_PAGE_SIZE: usize = 50;
const MAX_PAGE_SIZE: usize = 200;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewMailboxRequest {
    address: Option<String>,
    display_name: Option<String>,
    aliases: Option<Vec<String>>,
    quota_bytes: Option<i64>,
    daily_send_limit: Option<i64>,
    external_id: Option<String>,
    members: Option<Vec<NewMemberRequest>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewMemberRequest {
    user_id: Option<String>,
    permission: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MailboxChangeRequest {
    #[serde(default, deserialize_with = "even_null")]
    display_name: Option<Option<String>>,
    status: Option<String>,
    #[serde(default, deserialize_with = "even_null")]
    quota_bytes: Option<Option<i64>>,
    #[serde(default, deserialize_with = "even_null")]
    daily_send_limit: Option<Option<i64>>,
    #[serde(default, deserialize_with = "even_null")]
    external_id: Option<Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AliasRequest {
    address: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberRequest {
    permission: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MailboxAnswer {
    id: String,
    domain_id: String,
    address: String,
    display_name: String,
    status: &'static str,
    quota_bytes: Option<i64>,
    daily_send_limit: Option<i64>,
    external_id: Option<String>,
    created_at: String,
    deleted_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aliases: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    members: Option<Vec<MemberAnswer>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MemberAnswer {
    user_id: String,
    user_name: String,
    external_id: Option<String>,
    permission: &'static str,
}

struct Limits {
    quota_bytes: Option<i64>,
    daily_send_limit: Option<i64>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/mailboxes", get(list).post(create))
        .route("/mailboxes/{id}", get(show).patch(change).delete(remove))
        .route("/mailboxes/{id}/restore", post(restore))
        .route("/mailboxes/{id}/aliases", post(add_alias))
        .route("/mailboxes/{id}/aliases/{address}", delete(remove_alias))
        .route("/mailboxes/{id}/members/{userId}", put(set_member).delete(remove_member))
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant_with_one_of(&[Scope::Mailboxes, Scope::Compliance]).await?;
    let mut query = call.query();
    let filter = MailboxQuery {
        tenant_id: Some(caller.tenant.id),
        domain_id: query.id("domainId"),
        status: query.one_of(
            "status",
            MailboxStatus::of_name,
            format!("Must be one of: {}.", MailboxStatus::all_names()),
        ),
        limit: query.number("limit", DEFAULT_PAGE_SIZE, 1, MAX_PAGE_SIZE),
        cursor: query.cursor(),
    };
    let external_id = query.text(external_ids::FIELD, external_ids::LONGEST);
    let user_id = query.id("userId");
    query.check()?;
    let config = &call.api.storage.config;
    let mut found = match (user_id, &external_id) {
        (Some(user_id), _) => {
            let memberships = config.mailboxes_of_user(user_id).await?;
            memberships.into_iter().map(|membership| membership.mailbox).collect::<Vec<_>>()
        }
        (None, Some(external_id)) => {
            config.mailbox_by_external_id(caller.tenant.id, external_id).await?.into_iter().collect()
        }
        (None, None) => {
            let page = config.mailboxes(&filter).await.map_err(ApiError::of_page)?;
            let items = page.items.into_iter().map(mailbox_answer).collect();
            return answers::ok(&Listing { items, next_cursor: page.next_cursor });
        }
    };
    let has_external_id = |mailbox: &Mailbox| external_id.is_none() || mailbox.external_id == external_id;
    found.retain(|mailbox| is_wanted(mailbox, &filter) && has_external_id(mailbox));
    answers::ok(&Listing { items: found.into_iter().map(mailbox_answer).collect(), next_cursor: None })
}

fn is_wanted(mailbox: &Mailbox, filter: &MailboxQuery) -> bool {
    let has_status = match filter.status {
        Some(status) => mailbox.status == status,
        None => mailbox.status != MailboxStatus::Deleted,
    };
    has_status
        && Some(mailbox.tenant_id) == filter.tenant_id
        && filter.domain_id.is_none_or(|domain_id| mailbox.domain_id == domain_id)
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mailbox = find(&call, &caller).await?;
    answers::ok(&full_answer(&call.api, mailbox).await?)
}

pub(super) struct NewMailbox {
    pub address: String,
    pub display_name: String,
    pub quota_bytes: Option<i64>,
}

pub(super) async fn checked(api: &Api, caller: &TenantCaller, new: NewMailbox) -> Result<Mailbox, ApiError> {
    let (tenant_id, now) = (caller.tenant.id, api.clock.now());
    let domains = api.storage.config.domains(Some(tenant_id)).await?;
    let mut errors = FieldErrors::default();
    let address = checked_address(&domains, "mailbox.address", Some(&new.address), &mut errors);
    let display_name = checked_display_name(Some(&new.display_name), &mut errors);
    let limits = Limits { quota_bytes: new.quota_bytes, daily_send_limit: None };
    limits.check(api, caller, &mut errors);
    errors.check()?;
    refuse_too_many(api, tenant_id).await?;
    let mailbox = Mailbox {
        id: ids::new_id_at(now),
        tenant_id,
        domain_id: Uuid::nil(),
        address,
        display_name,
        status: MailboxStatus::Active,
        quota_bytes: new.quota_bytes,
        daily_send_limit: None,
        external_id: None,
        created_at: now,
        deleted_at: None,
    };
    refuse_taken(api, &mailbox, &[]).await?;
    Ok(mailbox)
}

pub(super) async fn add(
    api: &Api,
    mailbox: &Mailbox,
    aliases: &[String],
    members: &[MailboxMember],
) -> Result<(), ApiError> {
    if let Err(error) = api.storage.config.add_mailbox(mailbox, aliases, members).await {
        if error.is_conflict() {
            refuse_taken(api, mailbox, aliases).await?;
        }

        return Err(error.into());
    }

    Ok(())
}

async fn create(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let request = call.read::<NewMailboxRequest>().await?;
    let (config, tenant_id, now) = (&call.api.storage.config, caller.tenant.id, call.api.clock.now());
    let domains = config.domains(Some(tenant_id)).await?;
    let mut errors = FieldErrors::default();
    let address = checked_address(&domains, "address", request.address.as_deref(), &mut errors);
    let aliases = checked_aliases(&domains, &address, request.aliases.unwrap_or_default(), &mut errors);
    let display_name = checked_display_name(request.display_name.as_deref(), &mut errors);
    let limits = Limits { quota_bytes: request.quota_bytes, daily_send_limit: request.daily_send_limit };
    limits.check(&call.api, &caller, &mut errors);
    external_ids::check(request.external_id.as_deref(), &mut errors);
    let (id, asked_members) = (ids::new_id_at(now), request.members.unwrap_or_default());
    let members = if asked_members.is_empty() {
        Vec::new()
    } else {
        let users = config.dashboard_users_of_tenant(tenant_id).await?;
        let to_member = |(user_id, permission)| MailboxMember { mailbox_id: id, user_id, permission, created_at: now };
        checked_members(&users, &asked_members, &mut errors).into_iter().map(to_member).collect()
    };
    errors.check()?;
    refuse_too_many(&call.api, tenant_id).await?;
    let mailbox = Mailbox {
        id,
        tenant_id,
        domain_id: Uuid::nil(),
        address,
        display_name,
        status: MailboxStatus::Active,
        quota_bytes: limits.quota_bytes,
        daily_send_limit: limits.daily_send_limit,
        external_id: request.external_id,
        created_at: now,
        deleted_at: None,
    };
    refuse_taken(&call.api, &mailbox, &aliases).await?;
    add(&call.api, &mailbox, &aliases, &members).await?;
    call.note_object(&mailbox.address);
    note(&call.api, "created", &caller, &mailbox, "");
    let stored = config.mailbox(id).await?.ok_or_else(unknown_mailbox)?;
    let location = format!("{BASE_PATH}/mailboxes/{}", ids::compact(id));
    answers::created(&location, &full_answer(&call.api, stored).await?)
}

async fn change(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mut mailbox = find_usable(&call, &caller).await?;
    let request = call.read::<MailboxChangeRequest>().await?;
    let mut errors = FieldErrors::default();
    if let Some(display_name) = &request.display_name {
        mailbox.display_name = checked_display_name(display_name.as_deref(), &mut errors);
    }

    match request.status.as_deref().map(MailboxStatus::of_name) {
        None => {}
        Some(Some(status)) if status != MailboxStatus::Deleted => mailbox.status = status,
        Some(_) => errors.add("status", "Must be \"active\" or \"suspended\"."),
    }

    let asked =
        Limits { quota_bytes: request.quota_bytes.flatten(), daily_send_limit: request.daily_send_limit.flatten() };
    asked.check(&call.api, &caller, &mut errors);
    mailbox.quota_bytes = request.quota_bytes.unwrap_or(mailbox.quota_bytes);
    mailbox.daily_send_limit = request.daily_send_limit.unwrap_or(mailbox.daily_send_limit);
    if let Some(external_id) = request.external_id {
        external_ids::check(external_id.as_deref(), &mut errors);
        mailbox.external_id = external_id;
    }

    errors.check()?;
    refuse_taken_external_id(&call.api, &mailbox).await?;
    if !call.api.storage.config.update_mailbox(&mailbox).await? {
        return Err(deleted_mailbox());
    }

    note(&call.api, "updated", &caller, &mailbox, &format!(", {}", mailbox.status.name()));
    answers::ok(&full_answer(&call.api, mailbox).await?)
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mailbox = find(&call, &caller).await?;
    if call.api.storage.config.delete_mailbox(mailbox.id, call.api.clock.now()).await? {
        note(&call.api, "deleted", &caller, &mailbox, "");
    }

    answers::no_content()
}

async fn restore(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mailbox = find(&call, &caller).await?;
    if mailbox.status != MailboxStatus::Deleted {
        return answers::ok(&full_answer(&call.api, mailbox).await?);
    }

    refuse_too_many(&call.api, caller.tenant.id).await?;
    let deleted_after = call.api.clock.now() - RESTORABLE_FOR;
    if !call.api.storage.config.restore_mailbox(mailbox.id, deleted_after).await? {
        let detail = "A mailbox can be restored for 30 days after it was deleted. This one is being deleted for good.";
        return Err(ApiError::conflict(detail).reason("mailbox_expired"));
    }

    note(&call.api, "restored", &caller, &mailbox, "");
    let restored = find(&call, &caller).await?;
    answers::ok(&full_answer(&call.api, restored).await?)
}

async fn add_alias(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mailbox = find_usable(&call, &caller).await?;
    let request = call.read::<AliasRequest>().await?;
    let config = &call.api.storage.config;
    let domains = config.domains(Some(caller.tenant.id)).await?;
    let mut errors = FieldErrors::default();
    let address = checked_address(&domains, "address", request.address.as_deref(), &mut errors);
    errors.check()?;
    let existing = config.mailbox_addresses(mailbox.id).await?;
    if existing.iter().any(|one| one.address == address) {
        return answers::ok(&full_answer(&call.api, mailbox).await?);
    }

    if existing.len() > MAX_ALIASES {
        return Err(ApiError::invalid("address", format!("At most {MAX_ALIASES} aliases per mailbox.")));
    }

    refuse_taken_address(&call.api, &address).await?;
    if let Err(error) = config.add_mailbox_alias(&mailbox, &address, call.api.clock.now()).await {
        if error.is_conflict() {
            refuse_taken_address(&call.api, &address).await?;
        }

        return Err(error.into());
    }

    note(&call.api, "updated", &caller, &mailbox, &format!(", alias {address} added"));
    answers::ok(&full_answer(&call.api, mailbox).await?)
}

async fn remove_alias(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mailbox = find_usable(&call, &caller).await?;
    let alias = call.path_value("address").to_lowercase();
    if !call.api.storage.config.remove_mailbox_alias(mailbox.id, &alias).await? {
        return Err(ApiError::not_found("The mailbox has no such alias."));
    }

    note(&call.api, "updated", &caller, &mailbox, &format!(", alias {alias} removed"));
    answers::no_content()
}

async fn set_member(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mailbox = find_usable(&call, &caller).await?;
    let request = call.read::<MemberRequest>().await?;
    let config = &call.api.storage.config;
    let user_id = call.path_id("userId").ok_or_else(unknown_member)?;
    let user = config.dashboard_user(user_id).await?;
    let user = user.filter(|user| user.tenant_id == Some(caller.tenant.id)).ok_or_else(unknown_member)?;
    let mut errors = FieldErrors::default();
    let permission = checked_permission("permission", request.permission.as_deref(), &mut errors);
    errors.check()?;
    let members = config.mailbox_members(mailbox.id).await?;
    let current = members.iter().find(|member| member.user_id == user_id);
    if current.is_none() && members.len() >= MAX_MEMBERS {
        return Err(ApiError::conflict(format!("At most {MAX_MEMBERS} members per mailbox.")));
    }

    let created_at = current.map_or_else(|| call.api.clock.now(), |member| member.created_at);
    let member = MailboxMember { mailbox_id: mailbox.id, user_id, permission, created_at };
    config.set_mailbox_member(&member).await?;
    let detail = format!(", member {} may {}", ids::compact(user_id), permission.name());
    note(&call.api, "updated", &caller, &mailbox, &detail);
    answers::ok(&member_answer(&user, permission))
}

async fn remove_member(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mailbox = find_usable(&call, &caller).await?;
    let user_id = call.path_id("userId").ok_or_else(unknown_member)?;
    if !call.api.storage.config.remove_mailbox_member(mailbox.id, user_id).await? {
        return Err(unknown_member());
    }

    note(&call.api, "updated", &caller, &mailbox, &format!(", member {} removed", ids::compact(user_id)));
    answers::no_content()
}

async fn find(call: &Call, caller: &TenantCaller) -> Result<Mailbox, ApiError> {
    let id = call.path_id("id").ok_or_else(unknown_mailbox)?;
    let mailbox = call.api.storage.config.mailbox(id).await?;
    mailbox.filter(|mailbox| mailbox.tenant_id == caller.tenant.id).ok_or_else(unknown_mailbox)
}

async fn find_usable(call: &Call, caller: &TenantCaller) -> Result<Mailbox, ApiError> {
    let mailbox = find(call, caller).await?;
    if mailbox.status == MailboxStatus::Deleted { Err(deleted_mailbox()) } else { Ok(mailbox) }
}

fn unknown_mailbox() -> ApiError {
    ApiError::not_found("Mailbox not found.")
}

fn unknown_member() -> ApiError {
    ApiError::not_found("User not found in this tenant or mailbox.")
}

fn deleted_mailbox() -> ApiError {
    ApiError::conflict("The mailbox is deleted. Restore it first.").reason("mailbox_deleted")
}

fn checked_address(
    domains: &[Domain],
    field: impl Into<String>,
    address: Option<&str>,
    errors: &mut FieldErrors,
) -> String {
    let field: String = field.into();
    let Some((local_part, domain)) = address.and_then(split_address) else {
        let problem = "Enter an address such as anna.lee@example.com: letters a to z, digits, dots, dashes and \
                       underscores before the @.";
        errors.add(field, problem);
        return String::new();
    };
    if !domains.iter().any(|existing| existing.name == domain) {
        errors.add(field, format!("Add the domain {domain} to this tenant first."));
    }

    format!("{local_part}@{domain}")
}

pub(crate) fn split_address(address: &str) -> Option<(String, String)> {
    let (local_part, domain) = address.trim().rsplit_once('@')?;
    let local_part = local_part.to_ascii_lowercase();
    let is_allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte);
    let is_usable = LOCAL_PART_LENGTHS.contains(&local_part.len())
        && local_part.bytes().all(is_allowed)
        && !local_part.starts_with('.')
        && !local_part.ends_with('.')
        && !local_part.contains("..");
    let domain = names::normalize(domain).filter(|domain| local_part.len() + 1 + domain.len() <= LONGEST_ADDRESS)?;
    is_usable.then_some((local_part, domain))
}

fn checked_aliases(domains: &[Domain], address: &str, asked: Vec<String>, errors: &mut FieldErrors) -> Vec<String> {
    if asked.len() > MAX_ALIASES {
        errors.add("aliases", format!("At most {MAX_ALIASES} aliases per mailbox."));
        return Vec::new();
    }

    let mut aliases = Vec::with_capacity(asked.len());
    for (index, alias) in asked.iter().enumerate() {
        let alias = checked_address(domains, format!("aliases[{index}]"), Some(alias), errors);
        if alias != address && !aliases.contains(&alias) {
            aliases.push(alias);
        }
    }

    aliases
}

fn checked_display_name(name: Option<&str>, errors: &mut FieldErrors) -> String {
    let name = name.unwrap_or_default().trim();
    if !name.is_empty() && !is_name(name, MAX_DISPLAY_NAME_CHARS) {
        errors.add("displayName", format!("At most {MAX_DISPLAY_NAME_CHARS} characters without control characters."));
    }

    name.to_owned()
}

fn checked_members(
    users: &[DashboardUser],
    asked: &[NewMemberRequest],
    errors: &mut FieldErrors,
) -> Vec<(Uuid, MailboxPermission)> {
    if asked.len() > MAX_MEMBERS {
        errors.add("members", format!("At most {MAX_MEMBERS} members per mailbox."));
        return Vec::new();
    }

    let (mut seen, mut members) = (HashSet::new(), Vec::with_capacity(asked.len()));
    for (index, member) in asked.iter().enumerate() {
        let permission =
            checked_permission(format!("members[{index}].permission"), member.permission.as_deref(), errors);
        let user_id = member.user_id.as_deref().and_then(parse_id);
        let user = users.iter().find(|user| Some(user.id) == user_id);
        match user {
            None => errors.add(format!("members[{index}].userId"), "Unknown user of this tenant."),
            Some(user) if !seen.insert(user.id) => {
                errors.add(format!("members[{index}].userId"), "This user is listed twice.");
            }
            Some(user) => members.push((user.id, permission)),
        }
    }

    members
}

fn checked_permission(field: impl Into<String>, name: Option<&str>, errors: &mut FieldErrors) -> MailboxPermission {
    let field: String = field.into();
    name.and_then(MailboxPermission::of_name).unwrap_or_else(|| {
        errors.add(field, format!("Must be one of: {}.", MailboxPermission::all_names()));
        MailboxPermission::Read
    })
}

impl Limits {
    fn check(&self, api: &Api, caller: &TenantCaller, errors: &mut FieldErrors) {
        let (defaults, is_free) = (&api.settings().mail, caller.caller.serves_every_tenant());
        let checks = [
            ("quotaBytes", self.quota_bytes, QUOTAS, defaults.default_quota_bytes),
            ("dailySendLimit", self.daily_send_limit, DAILY_SEND_LIMITS, defaults.daily_send_limit),
        ];
        for (field, asked, allowed, default) in checks {
            let Some(asked) = asked else {
                continue;
            };
            if !allowed.contains(&asked) {
                errors.add(field, format!("Must be from {} to {}.", allowed.start(), allowed.end()));
            } else if asked > default && !is_free {
                errors.add(field, format!("Only an administrator of the server can set more than {default}."));
            }
        }
    }
}

async fn refuse_too_many(api: &Api, tenant_id: Uuid) -> Result<(), ApiError> {
    let max = api.limits().max_mailboxes_per_tenant;
    if api.storage.config.count_mailboxes(tenant_id).await? < max {
        return Ok(());
    }

    Err(ApiError::conflict(format!("At most {max} mailboxes per tenant.")).reason("too_many_mailboxes"))
}

async fn refuse_taken(api: &Api, mailbox: &Mailbox, aliases: &[String]) -> Result<(), ApiError> {
    refuse_taken_external_id(api, mailbox).await?;
    refuse_taken_address(api, &mailbox.address).await?;
    for alias in aliases {
        refuse_taken_address(api, alias).await?;
    }

    Ok(())
}

async fn refuse_taken_external_id(api: &Api, mailbox: &Mailbox) -> Result<(), ApiError> {
    let Some(external_id) = &mailbox.external_id else {
        return Ok(());
    };
    let owner = api.storage.config.mailbox_by_external_id(mailbox.tenant_id, external_id).await?;
    match owner.filter(|owner| owner.id != mailbox.id) {
        Some(owner) => Err(external_ids::taken("mailbox", owner.id)),
        None => Ok(()),
    }
}

async fn refuse_taken_address(api: &Api, address: &str) -> Result<(), ApiError> {
    let config = &api.storage.config;
    if config.gateway_link_by_address(address).await?.is_some() {
        let detail = format!("{address} already belongs to a linked server.");
        return Err(ApiError::conflict(detail).reason("address_taken"));
    }

    if config.mail_group_by_address(address).await?.is_some() {
        let detail = format!("{address} already belongs to a group.");
        return Err(ApiError::conflict(detail).reason("address_taken"));
    }

    let Some(owner) = config.mailbox_by_address(address).await? else {
        return Ok(());
    };
    let (detail, reason) = if owner.status == MailboxStatus::Deleted {
        let detail = format!("{address} belongs to a deleted mailbox. Restore that mailbox, or wait until it is gone.");
        (detail, "address_reserved")
    } else {
        (format!("{address} already belongs to a mailbox."), "address_taken")
    };
    Err(ApiError::conflict(detail).reason(reason).with("id", ids::compact(owner.id)))
}

fn note(api: &Api, action: &str, caller: &TenantCaller, mailbox: &Mailbox, detail: &str) {
    let (actor, id) = (caller.caller.label(), ids::compact(mailbox.id));
    let message = format!("Mailbox {action}: actor {actor}, mailbox {id} ({}){detail}", mailbox.address);
    api.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
    api.inbound_changes.note();
    api.verification.registrar().changes.note();
}

fn mailbox_answer(mailbox: Mailbox) -> MailboxAnswer {
    MailboxAnswer {
        id: ids::compact(mailbox.id),
        domain_id: ids::compact(mailbox.domain_id),
        address: mailbox.address,
        display_name: mailbox.display_name,
        status: mailbox.status.name(),
        quota_bytes: mailbox.quota_bytes,
        daily_send_limit: mailbox.daily_send_limit,
        external_id: mailbox.external_id,
        created_at: timestamps::iso_milliseconds(mailbox.created_at),
        deleted_at: optional_time(mailbox.deleted_at),
        aliases: None,
        members: None,
    }
}

async fn full_answer(api: &Api, mailbox: Mailbox) -> Result<MailboxAnswer, ApiError> {
    let config = &api.storage.config;
    let addresses = config.mailbox_addresses(mailbox.id).await?;
    let members = config.mailbox_members(mailbox.id).await?;
    let users =
        if members.is_empty() { Vec::new() } else { config.dashboard_users_of_tenant(mailbox.tenant_id).await? };
    let users: HashMap<_, _> = users.iter().map(|user| (user.id, user)).collect();
    let to_answer = |member: MailboxMember| {
        let user = users.get(&member.user_id)?;
        Some(member_answer(user, member.permission))
    };
    let is_alias = |address: &MailboxAddress| !address.is_primary;
    Ok(MailboxAnswer {
        aliases: Some(addresses.into_iter().filter(is_alias).map(|address| address.address).collect()),
        members: Some(members.into_iter().filter_map(to_answer).collect()),
        ..mailbox_answer(mailbox)
    })
}

fn member_answer(user: &DashboardUser, permission: MailboxPermission) -> MemberAnswer {
    MemberAnswer {
        user_id: ids::compact(user.id),
        user_name: user.user_name.clone(),
        external_id: user.external_id.clone(),
        permission: permission.name(),
    }
}
