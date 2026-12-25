use std::net::{IpAddr, TcpListener};
use std::sync::Arc;

use axum::Router;
use axum::routing::{get, put};
use eggmail_core::email_address::is_valid_host_name;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::SendingAddress;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::answers::{self, Answer, Listing, optional_id};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::json::Id;
use crate::api::text::is_name;
use crate::api::{Api, BASE_PATH};

const LONGEST_NAME: usize = 100;
const MOST_ADDRESSES: usize = 256;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddressRequest {
    name: String,
    address: String,
    host_name: String,
    #[serde(default = "yes")]
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChoiceRequest {
    sending_address_id: Option<Id>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddressAnswer {
    id: String,
    name: String,
    address: String,
    host_name: String,
    enabled: bool,
    is_on_this_server: bool,
    tenants: Vec<String>,
    created_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChoiceAnswer {
    sending_address_id: Option<String>,
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/sending-addresses", get(list).post(create))
        .route("/sending-addresses/{id}", put(replace).delete(remove))
        .route("/tenants/{id}/sending-address", get(show_choice).put(choose))
}

fn yes() -> bool {
    true
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let config = &call.api.storage.config;
    let users = config.tenants_with_a_sending_address().await?;
    let to_answer = |address: SendingAddress| {
        let tenants = users.iter().filter(|(_, chosen)| *chosen == address.id).map(|(tenant, _)| ids::compact(*tenant));
        AddressAnswer { tenants: tenants.collect(), ..address_answer(address) }
    };
    let items = config.sending_addresses().await?.into_iter().map(to_answer).collect();
    answers::ok(&Listing { items, next_cursor: None })
}

async fn create(call: Call) -> Answer {
    call.admin().await?;
    let request: AddressRequest = call.read().await?;
    if call.api.storage.config.sending_addresses().await?.len() >= MOST_ADDRESSES {
        return Err(ApiError::conflict(format!("At most {MOST_ADDRESSES} addresses.")).reason("too_many_addresses"));
    }

    let now = call.api.clock.now();
    let blank = SendingAddress {
        id: ids::new_id_at(now),
        name: String::new(),
        address: String::new(),
        host_name: String::new(),
        enabled: true,
        created_at: now,
    };
    let address = save(&call, blank, request).await?;
    let location = format!("{BASE_PATH}/admin/sending-addresses/{}", ids::compact(address.id));
    answers::created(&location, &address_answer(address))
}

async fn replace(call: Call) -> Answer {
    call.admin().await?;
    let current = find(&call, call.path_id("id")).await?.ok_or_else(unknown_address)?;
    let request: AddressRequest = call.read().await?;
    answers::ok(&address_answer(save(&call, current, request).await?))
}

async fn remove(call: Call) -> Answer {
    call.admin().await?;
    let address = find(&call, call.path_id("id")).await?.ok_or_else(unknown_address)?;
    call.api.storage.config.delete_sending_address(address.id).await?;
    (call.api.refresh_routes)();
    call.note_object(&address.name);
    answers::no_content()
}

async fn show_choice(call: Call) -> Answer {
    call.admin().await?;
    let id = call.path_id("id").ok_or_else(unknown_tenant)?;
    let tenant = call.api.storage.config.tenant(id).await?.ok_or_else(unknown_tenant)?;
    answers::ok(&ChoiceAnswer { sending_address_id: optional_id(tenant.sending_address_id) })
}

async fn choose(call: Call) -> Answer {
    call.admin().await?;
    let id = call.path_id("id").ok_or_else(unknown_tenant)?;
    let request: ChoiceRequest = call.read().await?;
    let chosen = request.sending_address_id.map(|Id(id)| id);
    if chosen.is_some() && find(&call, chosen).await?.is_none() {
        return Err(ApiError::invalid("sendingAddressId", "There is no such sending address."));
    }

    let config = &call.api.storage.config;
    let tenant = config.tenant(id).await?.ok_or_else(unknown_tenant)?;
    config.set_tenant_sending_address(tenant.id, chosen).await?;
    (call.api.refresh_routes)();
    call.note_object(&tenant.name);
    call.note_detail("sendingAddressId", optional_id(chosen));
    answers::ok(&ChoiceAnswer { sending_address_id: optional_id(chosen) })
}

async fn find(call: &Call, id: Option<Uuid>) -> Result<Option<SendingAddress>, ApiError> {
    let addresses = call.api.storage.config.sending_addresses().await?;
    Ok(addresses.into_iter().find(|address| Some(address.id) == id))
}

async fn save(call: &Call, current: SendingAddress, request: AddressRequest) -> Result<SendingAddress, ApiError> {
    let mut errors = FieldErrors::default();
    let name = request.name.trim();
    if !is_name(name, LONGEST_NAME) {
        errors.add("name", format!("Use 1 to {LONGEST_NAME} characters without control characters."));
    }

    let address = request.address.trim().parse::<IpAddr>().ok().map(|address| address.to_canonical());
    let is_usable = |address: &IpAddr| !address.is_unspecified() && !address.is_multicast();
    let address = address.filter(is_usable);
    if address.is_none() {
        errors.add("address", "Must be an IPv4 or IPv6 address of this server.");
    }

    let host_name = request.host_name.trim().trim_end_matches('.').to_ascii_lowercase();
    if !is_valid_host_name(&host_name) || !host_name.contains('.') {
        errors.add("hostName", "Must be the full name the address has in DNS, such as out2.example.com.");
    }

    errors.check()?;
    let changed = SendingAddress {
        name: name.to_owned(),
        address: address.map(|address| address.to_string()).unwrap_or_default(),
        host_name,
        enabled: request.enabled,
        ..current
    };
    call.api.storage.config.set_sending_address(&changed).await.map_err(|error| {
        if error.is_conflict() {
            ApiError::conflict("This address is on the list already.").reason("address_taken")
        } else {
            error.into()
        }
    })?;
    (call.api.refresh_routes)();
    call.note_object(&changed.name);
    Ok(changed)
}

fn address_answer(address: SendingAddress) -> AddressAnswer {
    let is_here = |address: IpAddr| TcpListener::bind((address, 0)).is_ok();
    AddressAnswer {
        id: ids::compact(address.id),
        is_on_this_server: address.address.parse().is_ok_and(is_here),
        name: address.name,
        address: address.address,
        host_name: address.host_name,
        enabled: address.enabled,
        tenants: Vec::new(),
        created_at: timestamps::iso_milliseconds(address.created_at),
    }
}

fn unknown_address() -> ApiError {
    ApiError::not_found("Sending address not found.")
}

fn unknown_tenant() -> ApiError {
    ApiError::not_found("Tenant not found.")
}
