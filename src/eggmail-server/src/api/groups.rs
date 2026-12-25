use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::{EmailAddress, ids, timestamps};
use eggmail_storage::records::{Domain, GroupWriters, MailGroup, MailGroupMember};
use eggmail_storage::stores::config::ConfigStore;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::answers::{self, Answer, Listing};
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::external_ids;
use super::json::even_null;
use super::mailboxes::split_address;
use super::text::is_name;
use super::{Api, BASE_PATH};

pub const MOST_MEMBERS: usize = 2000;
const MOST_GROUPS: usize = 1000;
const LONGEST_NAME: usize = 200;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct GroupRequest {
    address: Option<String>,
    name: Option<String>,
    who_may_write: Option<String>,
    is_moderated: Option<bool>,
    members: Option<Vec<MemberRequest>>,
    #[serde(deserialize_with = "even_null")]
    external_id: Option<Option<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MemberRequest {
    address: String,
    #[serde(default)]
    is_moderator: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GroupAnswer {
    id: String,
    domain_id: String,
    address: String,
    name: String,
    who_may_write: &'static str,
    is_moderated: bool,
    external_id: Option<String>,
    created_at: String,
    members: Vec<MemberAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MemberAnswer {
    address: String,
    is_moderator: bool,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/groups", get(list).post(create)).route("/groups/{id}", get(show).patch(change).delete(remove))
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let config = &call.api.storage.config;
    let mut members = config.members_of_mail_groups(caller.tenant.id).await?;
    let groups = config.mail_groups(caller.tenant.id).await?;
    let to_answer = |group: MailGroup| {
        let members = members.remove(&group.id).unwrap_or_default();
        group_answer(group, members)
    };
    answers::ok(&Listing { items: groups.into_iter().map(to_answer).collect(), next_cursor: None })
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let group = find(&call, &caller).await?;
    let members = call.api.storage.config.mail_group_members(group.id).await?;
    answers::ok(&group_answer(group, members))
}

async fn create(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let request: GroupRequest = call.read().await?;
    let config = &call.api.storage.config;
    refuse_too_many(config, caller.tenant.id).await?;
    let now = call.api.clock.now();
    let blank = MailGroup {
        id: ids::new_id_at(now),
        tenant_id: caller.tenant.id,
        domain_id: Uuid::nil(),
        address: String::new(),
        name: String::new(),
        who_may_write: GroupWriters::Company,
        is_moderated: false,
        external_id: None,
        created_at: now,
    };
    let members = request.members.as_ref().map_or(0, Vec::len);
    let (group, members_kept) = save(&call, &caller, blank, request, true).await?;
    call.note_detail("members", members);
    let location = format!("{BASE_PATH}/groups/{}", ids::compact(group.id));
    answers::created(&location, &group_answer(group, members_kept))
}

pub async fn refuse_too_many(config: &ConfigStore, tenant_id: Uuid) -> Result<(), ApiError> {
    if config.mail_groups(tenant_id).await?.len() >= MOST_GROUPS {
        return Err(ApiError::conflict(format!("At most {MOST_GROUPS} groups.")).reason("too_many_groups"));
    }

    Ok(())
}

async fn change(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let group = find(&call, &caller).await?;
    let request: GroupRequest = call.read().await?;
    let (group, members) = save(&call, &caller, group, request, false).await?;
    answers::ok(&group_answer(group, members))
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::People).await?;
    let group = find(&call, &caller).await?;
    call.api.storage.config.delete_mail_group(caller.tenant.id, group.id).await?;
    call.api.inbound_changes.note();
    call.note_object(&group.address);
    answers::no_content()
}

async fn save(
    call: &Call,
    caller: &TenantCaller,
    mut group: MailGroup,
    request: GroupRequest,
    is_new: bool,
) -> Result<(MailGroup, Vec<MailGroupMember>), ApiError> {
    let config = &call.api.storage.config;
    let domains = config.domains(Some(caller.tenant.id)).await?;
    let mut errors = FieldErrors::default();
    if is_new || request.address.is_some() {
        match own_address(&domains, request.address.as_deref().unwrap_or_default()) {
            Some((address, domain)) => (group.address, group.domain_id) = (address, domain.id),
            None => errors.add("address", "Use an address on a domain of the company, such as team@example.com."),
        }
    }

    let is_named = request.name.is_some() || !group.address.is_empty();
    if (is_new && is_named) || request.name.is_some() {
        group.name = request.name.as_deref().unwrap_or(&group.address).trim().to_owned();
        if !is_name(&group.name, LONGEST_NAME) {
            errors.add("name", format!("Use 1 to {LONGEST_NAME} characters without control characters."));
        }
    }

    if let Some(who) = &request.who_may_write {
        match GroupWriters::of_name(who) {
            Some(who) => group.who_may_write = who,
            None => errors.add("whoMayWrite", format!("Must be one of: {}.", GroupWriters::all_names())),
        }
    }

    group.is_moderated = request.is_moderated.unwrap_or(group.is_moderated);
    if let Some(external_id) = request.external_id {
        external_ids::check(external_id.as_deref(), &mut errors);
        group.external_id = external_id;
    }

    let created_at = call.api.clock.now();
    let members = request.members.map(|members| checked_members(&group, members, created_at, &mut errors));
    errors.check()?;
    if let Some(external_id) = &group.external_id {
        let owner = config.mail_group_by_external_id(caller.tenant.id, external_id).await?;
        if let Some(owner) = owner.filter(|owner| owner.id != group.id) {
            return Err(external_ids::taken("group", owner.id));
        }
    }

    let after = match &members {
        Some(members) => members.clone(),
        None => config.mail_group_members(group.id).await?,
    };
    if group.is_moderated && !after.iter().any(|member| member.is_moderator) {
        return Err(ApiError::invalid("members", "A moderated group needs a member who decides."));
    }

    config.set_mail_group(&group, members.as_deref()).await.map_err(|error| {
        if error.is_conflict() {
            ApiError::conflict("The address belongs to a mailbox, a group or a linked server.").reason("address_taken")
        } else {
            error.into()
        }
    })?;
    call.api.inbound_changes.note();
    call.note_object(&group.address);
    Ok((group, after))
}

fn own_address<'d>(domains: &'d [Domain], address: &str) -> Option<(String, &'d Domain)> {
    let (local_part, domain) = split_address(address)?;
    let domain = domains.iter().find(|existing| existing.name == domain)?;
    Some((format!("{local_part}@{}", domain.name), domain))
}

fn checked_members(
    group: &MailGroup,
    members: Vec<MemberRequest>,
    created_at: time::OffsetDateTime,
    errors: &mut FieldErrors,
) -> Vec<MailGroupMember> {
    if members.len() > MOST_MEMBERS {
        errors.add("members", format!("At most {MOST_MEMBERS} members."));
        return Vec::new();
    }

    let mut checked: Vec<MailGroupMember> = Vec::with_capacity(members.len());
    for (index, member) in members.into_iter().enumerate() {
        let address = member.address.trim().to_lowercase();
        let is_usable = EmailAddress::parse(&address, true)
            .is_ok_and(|address| !address.is_null() && !address.is_address_literal());
        if !is_usable || address == group.address {
            errors.add(format!("members[{index}].address"), "Enter the address of a person or of another group.");
        } else if checked.iter().all(|known| known.address != address) {
            checked.push(MailGroupMember {
                group_id: group.id,
                address,
                is_moderator: member.is_moderator,
                created_at,
            });
        }
    }

    checked
}

async fn find(call: &Call, caller: &TenantCaller) -> Result<MailGroup, ApiError> {
    let unknown = || ApiError::not_found("Group not found.");
    let id = call.path_id("id").ok_or_else(unknown)?;
    call.api.storage.config.mail_group(caller.tenant.id, id).await?.ok_or_else(unknown)
}

fn group_answer(group: MailGroup, members: Vec<MailGroupMember>) -> GroupAnswer {
    let to_member =
        |member: MailGroupMember| MemberAnswer { address: member.address, is_moderator: member.is_moderator };
    GroupAnswer {
        id: ids::compact(group.id),
        domain_id: ids::compact(group.domain_id),
        address: group.address,
        name: group.name,
        who_may_write: group.who_may_write.name(),
        is_moderated: group.is_moderated,
        external_id: group.external_id,
        created_at: timestamps::iso_milliseconds(group.created_at),
        members: members.into_iter().map(to_member).collect(),
    }
}
