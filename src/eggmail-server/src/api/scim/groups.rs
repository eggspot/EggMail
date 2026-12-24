use std::collections::HashMap;

use axum::response::Response;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{Domain, DomainStatus, GroupWriters, MailGroup, MailGroupMember};
use http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::patch::{Change, PatchRequest, text};
use super::{Asked, GROUP, ScimAnswer, ScimError, answer, checked_external_id, location, note};
use crate::api::authentication::{Scope, TenantCaller};
use crate::api::call::Call;
use crate::api::groups::{MOST_MEMBERS, refuse_too_many};

const LONGEST_NAME: usize = 200;
const LONGEST_LOCAL_PART: usize = 50;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct GroupResource {
    display_name: Option<String>,
    external_id: Option<String>,
    members: Option<Vec<Value>>,
}

struct People {
    address_of: HashMap<String, String>,
    id_of: HashMap<String, String>,
}

impl People {
    async fn of(call: &Call, caller: &TenantCaller) -> Result<Self, ScimError> {
        let users = call.api.storage.config.dashboard_users_of_tenant(caller.tenant.id).await?;
        let with_address = users.iter().filter(|user| user.user_name.contains('@'));
        let pairs: Vec<(String, String)> =
            with_address.map(|user| (ids::compact(user.id), user.user_name.clone())).collect();
        Ok(Self {
            id_of: pairs.iter().map(|(id, address)| (address.clone(), id.clone())).collect(),
            address_of: pairs.into_iter().collect(),
        })
    }

    fn addresses(&self, members: &[Value]) -> Vec<String> {
        let id = |member: &Value| member.get("value").or(Some(member)).and_then(Value::as_str).map(str::to_owned);
        members.iter().filter_map(id).filter_map(|id| self.address_of.get(&id.replace('-', "")).cloned()).collect()
    }
}

pub(super) async fn list(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let asked = Asked::of(&call)?;
    let config = &call.api.storage.config;
    let mut groups = config.mail_groups(caller.tenant.id).await?;
    if let Some((attribute, value)) = &asked.filter {
        match attribute.as_str() {
            "displayname" => groups.retain(|group| group.name == *value),
            "externalid" => groups.retain(|group| group.external_id.as_ref() == Some(value)),
            "id" => groups.retain(|group| ids::compact(group.id) == *value),
            _ => return Err(ScimError::invalid(format!("Groups cannot be found by '{attribute}'."))),
        }
    }

    let people = People::of(&call, &caller).await?;
    let members = config.members_of_mail_groups(caller.tenant.id).await?;
    let without_members = call.query().value("excludedAttributes").is_some_and(|names| names.contains("members"));
    let to_resource = |group: &MailGroup| {
        let members = members.get(&group.id).filter(|_| !without_members).map(Vec::as_slice).unwrap_or_default();
        resource(&call, group, members, &people)
    };
    Ok(asked.page(groups.iter().map(to_resource).collect()))
}

pub(super) async fn show(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let group = find(&call, &caller).await?;
    let members = call.api.storage.config.mail_group_members(group.id).await?;
    let people = People::of(&call, &caller).await?;
    Ok(answer(StatusCode::OK, &resource(&call, &group, &members, &people)))
}

pub(super) async fn create(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let request: GroupResource = call.read().await?;
    let name = checked_name(request.display_name.as_deref())?;
    let external_id = checked_external_id(request.external_id)?;
    let config = &call.api.storage.config;
    refuse_too_many(config, caller.tenant.id).await?;
    let domains = config.domains(Some(caller.tenant.id)).await?;
    let domain = domains.iter().find(|domain| domain.status == DomainStatus::Verified).or(domains.first());
    let domain = domain.ok_or_else(|| ScimError::invalid("The company has no domain yet."))?;
    let now = call.api.clock.now();
    let group = MailGroup {
        id: ids::new_id_at(now),
        tenant_id: caller.tenant.id,
        domain_id: domain.id,
        address: free_address(&call, &name, domain).await?,
        name,
        who_may_write: GroupWriters::Company,
        is_moderated: false,
        external_id,
        created_at: now,
    };
    let people = People::of(&call, &caller).await?;
    let addresses = people.addresses(request.members.as_deref().unwrap_or_default());
    let members = save(&call, &group, addresses).await?;
    note(&call, &caller, "groups.add", "group", ids::compact(group.id), &group.address).await;
    Ok(answer(StatusCode::CREATED, &resource(&call, &group, &members, &people)))
}

pub(super) async fn replace(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let mut group = find(&call, &caller).await?;
    let request: GroupResource = call.read().await?;
    group.name = checked_name(request.display_name.as_deref())?;
    group.external_id = checked_external_id(request.external_id)?;
    let people = People::of(&call, &caller).await?;
    let current = call.api.storage.config.mail_group_members(group.id).await?;
    let mut addresses = people.addresses(request.members.as_deref().unwrap_or_default());
    addresses.extend(outsiders(&current, &people));
    let members = save(&call, &group, addresses).await?;
    note(&call, &caller, "groups.change", "group", ids::compact(group.id), &group.address).await;
    Ok(answer(StatusCode::OK, &resource(&call, &group, &members, &people)))
}

pub(super) async fn patch(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let mut group = find(&call, &caller).await?;
    let request: PatchRequest = call.read().await?;
    let people = People::of(&call, &caller).await?;
    let current = call.api.storage.config.mail_group_members(group.id).await?;
    let mut addresses: Vec<String> = current.iter().map(|member| member.address.clone()).collect();
    for (change, path, value) in request.changes()? {
        if path == "displayname" {
            group.name = checked_name(value.as_str())?;
        } else if path == "externalid" {
            group.external_id = checked_external_id(text(&value))?;
        } else if path.starts_with("members") {
            let listed = match value {
                Value::Array(members) => members,
                Value::Null => Vec::new(),
                member => vec![member],
            };
            let means_everybody = path == "members" && listed.is_empty();
            let mut named = people.addresses(&listed);
            named.extend(id_in_path(&path).and_then(|id| people.address_of.get(&id).cloned()));
            match change {
                Change::Add => addresses.extend(named),
                Change::Remove if means_everybody => addresses = outsiders(&current, &people),
                Change::Remove => addresses.retain(|address| !named.contains(address)),
                Change::Set => {
                    addresses = named;
                    addresses.extend(outsiders(&current, &people));
                }
            }
        }
    }

    let members = save(&call, &group, addresses).await?;
    note(&call, &caller, "groups.change", "group", ids::compact(group.id), &group.address).await;
    Ok(answer(StatusCode::OK, &resource(&call, &group, &members, &people)))
}

pub(super) async fn remove(call: Call) -> ScimAnswer {
    let caller = call.tenant(Scope::People).await?;
    let group = find(&call, &caller).await?;
    call.api.storage.config.delete_mail_group(caller.tenant.id, group.id).await?;
    call.api.inbound_changes.note();
    note(&call, &caller, "groups.remove", "group", ids::compact(group.id), &group.address).await;
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    Ok(response)
}

fn outsiders(members: &[MailGroupMember], people: &People) -> Vec<String> {
    members.iter().map(|member| member.address.clone()).filter(|address| !people.id_of.contains_key(address)).collect()
}

fn id_in_path(path: &str) -> Option<String> {
    let (_, rest) = path.split_once("value eq \"")?;
    rest.split_once('"').map(|(id, _)| id.replace('-', ""))
}

async fn save(call: &Call, group: &MailGroup, addresses: Vec<String>) -> Result<Vec<MailGroupMember>, ScimError> {
    let config = &call.api.storage.config;
    let current = config.mail_group_members(group.id).await?;
    let mut members: Vec<MailGroupMember> = Vec::new();
    for address in addresses {
        if members.iter().all(|member| member.address != address) {
            let known = current.iter().find(|member| member.address == address).cloned();
            members.push(known.unwrap_or_else(|| MailGroupMember {
                group_id: group.id,
                address,
                is_moderator: false,
                created_at: call.api.clock.now(),
            }));
        }
    }

    if members.len() > MOST_MEMBERS {
        return Err(ScimError::invalid(format!("At most {MOST_MEMBERS} members.")));
    }

    config.set_mail_group(group, Some(&members)).await.map_err(|error| {
        if error.is_conflict() { ScimError::taken("The address or the external id is taken.") } else { error.into() }
    })?;
    call.api.inbound_changes.note();
    Ok(members)
}

async fn free_address(call: &Call, name: &str, domain: &Domain) -> Result<String, ScimError> {
    let config = &call.api.storage.config;
    let lower = name.to_lowercase();
    let words = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
    let mut local_part: String = words.collect::<Vec<_>>().join("-").chars().take(LONGEST_LOCAL_PART).collect();
    if local_part.is_empty() {
        "group".clone_into(&mut local_part);
    }

    for number in 1..100 {
        let suffix = if number == 1 { String::new() } else { format!("-{number}") };
        let address = format!("{local_part}{suffix}@{}", domain.name);
        let is_taken = config.mailbox_by_address(&address).await?.is_some()
            || config.mail_group_by_address(&address).await?.is_some();
        if !is_taken {
            return Ok(address);
        }
    }

    Err(ScimError::taken("No free address was found for this group."))
}

fn checked_name(name: Option<&str>) -> Result<String, ScimError> {
    let name = name.unwrap_or_default().trim();
    if name.is_empty() || name.chars().count() > LONGEST_NAME || name.chars().any(char::is_control) {
        return Err(ScimError::invalid("displayName is required."));
    }

    Ok(name.to_owned())
}

async fn find(call: &Call, caller: &TenantCaller) -> Result<MailGroup, ScimError> {
    let id = call.path_id("id").ok_or_else(ScimError::not_found)?;
    call.api.storage.config.mail_group(caller.tenant.id, id).await?.ok_or_else(ScimError::not_found)
}

fn resource(call: &Call, group: &MailGroup, members: &[MailGroupMember], people: &People) -> Value {
    let id = ids::compact(group.id);
    let known = members.iter().filter_map(|member| Some((people.id_of.get(&member.address)?, &member.address)));
    let members: Vec<Value> = known.map(|(id, address)| json!({ "value": id, "display": address })).collect();
    json!({
        "schemas": [GROUP],
        "id": id,
        "externalId": group.external_id,
        "displayName": group.name,
        "members": members,
        "meta": {
            "resourceType": "Group",
            "created": timestamps::iso_milliseconds(group.created_at),
            "location": location(call, &format!("Groups/{id}")),
        },
    })
}
