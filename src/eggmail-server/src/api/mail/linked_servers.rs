use std::collections::HashMap;

use eggmail_core::log::LogLevel;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    DashboardRole, Domain, DomainStatus, GatewayLink, GatewayLinkApproval, GatewayLinkRequest, HeldGatewayMail,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::answers::{self, Answer, Listing};
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::gateway::{code_in, note_changed_addresses, opened, remove_link};
use crate::api::mailboxes::split_address;
use crate::api::{Api, BASE_PATH, LOG_SOURCE};

const RESERVED_NAMES: [&str; 30] = [
    "abuse",
    "admin",
    "administrator",
    "billing",
    "contact",
    "help",
    "hostmaster",
    "info",
    "legal",
    "mail",
    "mailer-daemon",
    "marketing",
    "news",
    "no-reply",
    "noc",
    "noreply",
    "office",
    "payments",
    "postmaster",
    "privacy",
    "root",
    "sales",
    "security",
    "ssladmin",
    "ssladministrator",
    "support",
    "sysadmin",
    "team",
    "usenet",
    "webmaster",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedServerCapability {
    shared_domain: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkRequestAnswer {
    code: String,
    name: String,
    asked_from: String,
    created_at: String,
    expires_at: String,
    shared_domain: Option<String>,
    own_domains: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalRequest {
    code: Option<String>,
    address: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedServerAnswer {
    id: String,
    name: String,
    domain: String,
    is_shared: bool,
    addresses: Vec<String>,
    waiting_messages: i64,
    waiting_bytes: i64,
    sent_today: i64,
    created_at: String,
    last_connected_at: String,
}

pub fn capability(api: &Api) -> Option<LinkedServerCapability> {
    let settings = api.gateway.settings();
    settings.enabled.then(|| LinkedServerCapability { shared_domain: settings.shared_domain.clone() })
}

pub async fn show_request(call: Call) -> Answer {
    let person = call.person_signed_in().await?;
    let request = asked_request(&call).await?;
    let shared_domain = shared_domain(&call.api).await?.map(|domain| domain.name);
    let mut own_domains = own_domains(&call.api, &person).await?;
    own_domains.retain(|domain| Some(domain) != shared_domain.as_ref());
    answers::ok(&LinkRequestAnswer {
        code: request.code,
        name: request.name,
        asked_from: request.asked_from,
        created_at: timestamps::iso_milliseconds(request.created_at),
        expires_at: timestamps::iso_milliseconds(request.expires_at),
        shared_domain,
        own_domains,
    })
}

pub async fn refuse(call: Call) -> Answer {
    call.person_signed_in().await?;
    let request = asked_request(&call).await?;
    call.api.storage.config.delete_gateway_link_request(&request.code).await?;
    answers::no_content()
}

pub async fn list(call: Call) -> Answer {
    let person = call.person().await?;
    let links = call.api.storage.config.gateway_links_of_user(person.user_id).await?;
    answers::ok(&Listing { items: answers_of(&call.api, links).await?, next_cursor: None })
}

pub async fn approve(call: Call) -> Answer {
    let person = call.person_signed_in().await?;
    let gateway = opened(&call.api)?;
    let asked = call.read::<ApprovalRequest>().await?;
    let mut errors = FieldErrors::default();
    let code = asked.code.as_deref().and_then(code_in);
    if code.is_none() {
        errors.add("code", "Enter the code the server shows, such as BCDF-GHJK.");
    }

    let address = asked.address.as_deref().and_then(split_address);
    if address.is_none() {
        errors.add("address", "Enter an address such as my-server@example.com.");
    }

    errors.check()?;
    let (local_part, domain_name) = address.unwrap_or_default();
    let domain = domain_for(&call.api, &person, &local_part, &domain_name).await?;
    let (config, now) = (&call.api.storage.config, call.api.clock.now());
    let request = config.gateway_link_request(&code.unwrap_or_default(), now).await?.ok_or_else(expired)?;
    let link = GatewayLink {
        id: ids::new_id_at(now),
        tenant_id: domain.tenant_id,
        user_id: person.user_id,
        is_shared: gateway.settings().shared_domain.as_ref() == Some(&domain.name),
        domain_id: domain.id,
        name: request.name,
        secret_hash: request.secret_hash,
        send_day: 0,
        send_count: 0,
        created_at: now,
        last_connected_at: now,
    };
    let address = format!("{local_part}@{}", domain.name);
    let max = gateway.settings().max_servers_per_person;
    match config.approve_gateway_link(&link, &address, max).await? {
        GatewayLinkApproval::Linked => {}
        GatewayLinkApproval::RequestGone => return Err(expired()),
        GatewayLinkApproval::AddressTaken => {
            let detail = format!("{address} is not available. Choose another one.");
            return Err(ApiError::conflict(detail).reason("address_taken"));
        }
        GatewayLinkApproval::TooManyLinks => {
            let detail = format!("There are {max} linked servers already. Remove one that is no longer used.");
            return Err(ApiError::conflict(detail).reason("too_many_servers"));
        }
        GatewayLinkApproval::TooManyFormerAddresses => {
            let detail = format!("Too many addresses of {} were given up. Take one of them again.", domain.name);
            return Err(ApiError::conflict(detail).reason("too_many_former_addresses"));
        }
    }

    note_changed_addresses(&call.api);
    let (actor, id) = (&person.user_name, ids::compact(link.id));
    let message = format!("Linked server added: actor user {actor}, server {id} ({}), address {address}", link.name);
    call.api.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
    let location = format!("{BASE_PATH}/mail/linked-servers/{id}");
    let answer = answers_of(&call.api, vec![link]).await?.pop().ok_or_else(unknown_server)?;
    answers::created(&location, &answer)
}

pub async fn remove(call: Call) -> Answer {
    let person = call.person().await?;
    let link = find(&call).await?.filter(|link| link.user_id == person.user_id).ok_or_else(unknown_server)?;
    if !remove_link(&call.api, &link, &format!("user {}", person.user_name)).await? {
        return Err(unknown_server());
    }

    answers::no_content()
}

pub async fn find(call: &Call) -> Result<Option<GatewayLink>, ApiError> {
    match call.path_id("serverId") {
        Some(id) => Ok(call.api.storage.config.gateway_link(id).await?),
        None => Ok(None),
    }
}

pub fn unknown_server() -> ApiError {
    ApiError::not_found("Linked server not found.")
}

pub async fn answers_of(api: &Api, links: Vec<GatewayLink>) -> Result<Vec<LinkedServerAnswer>, ApiError> {
    let (config, now) = (&api.storage.config, api.clock.now());
    let held = if links.is_empty() { Vec::new() } else { api.storage.inbound.held_gateway_mail(None).await? };
    let held: HashMap<Uuid, HeldGatewayMail> = held.into_iter().map(|held| (held.link_id, held)).collect();
    let mut found = Vec::with_capacity(links.len());
    for link in links {
        let Some(domain) = config.domain(link.domain_id).await? else {
            continue;
        };
        let addresses = config.gateway_addresses(Some(link.id)).await?;
        let (waiting_messages, waiting_bytes) = held.get(&link.id).map_or((0, 0), |held| (held.messages, held.bytes));
        found.push(LinkedServerAnswer {
            id: ids::compact(link.id),
            domain: domain.name,
            is_shared: link.is_shared,
            addresses: addresses.into_iter().map(|address| address.address).collect(),
            waiting_messages,
            waiting_bytes,
            sent_today: link.sent_on(now),
            created_at: timestamps::iso_milliseconds(link.created_at),
            last_connected_at: timestamps::iso_milliseconds(link.last_connected_at),
            name: link.name,
        });
    }

    Ok(found)
}

async fn asked_request(call: &Call) -> Result<GatewayLinkRequest, ApiError> {
    opened(&call.api)?;
    let code = code_in(call.path_value("code")).ok_or_else(unknown_request)?;
    let request = call.api.storage.config.gateway_link_request(&code, call.api.clock.now()).await?;
    request.ok_or_else(unknown_request)
}

fn unknown_request() -> ApiError {
    ApiError::not_found("No server waits with this code. Codes last 10 minutes: run the command on the server again.")
}

fn expired() -> ApiError {
    let detail = "No server waits with this code any more. Codes last 10 minutes: run the command on the server again.";
    ApiError::conflict(detail).reason("request_expired")
}

async fn domain_for(api: &Api, person: &Person, local_part: &str, name: &str) -> Result<Domain, ApiError> {
    if let Some(shared) = shared_domain(api).await?.filter(|domain| domain.name == name) {
        if RESERVED_NAMES.contains(&local_part) {
            let detail = format!("{local_part}@{name} is not available. Choose another one.");
            return Err(ApiError::conflict(detail).reason("address_taken"));
        }

        return Ok(shared);
    }

    let is_own = own_domains(api, person).await?.iter().any(|own| own == name);
    let domain = if is_own { api.storage.config.find_domain(name).await? } else { None };
    domain.ok_or_else(|| ApiError::invalid("address", format!("No linked server can use the domain {name}.")))
}

async fn shared_domain(api: &Api) -> Result<Option<Domain>, ApiError> {
    let Some(name) = &api.gateway.settings().shared_domain else {
        return Ok(None);
    };
    let domain = api.storage.config.find_domain(name).await?;
    Ok(domain.filter(|domain| domain.status == DomainStatus::Verified))
}

async fn own_domains(api: &Api, person: &Person) -> Result<Vec<String>, ApiError> {
    let config = &api.storage.config;
    let user = config.dashboard_user(person.user_id).await?;
    if user.is_none_or(|user| user.role != DashboardRole::Tenant) {
        return Ok(Vec::new());
    }

    let domains = config.domains(Some(person.tenant.id)).await?;
    let verified = domains.into_iter().filter(|domain| domain.status == DomainStatus::Verified);
    Ok(verified.map(|domain| domain.name).collect())
}
