mod api_keys;
mod audit;
mod bounce_keys;
mod certificates;
mod linked_servers;
mod maintenance;
mod sending_addresses;
mod status;
mod storage_switch;
mod tenants;

use std::sync::Arc;

use axum::Router;

use super::{Api, routing, settings, usage, users};

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .merge(status::routes())
        .merge(tenants::routes())
        .merge(usage::admin_routes())
        .merge(audit::routes())
        .merge(sending_addresses::routes())
        .merge(api_keys::routes())
        .merge(users::admin_routes())
        .merge(settings::global_routes())
        .merge(certificates::routes())
        .merge(maintenance::routes())
        .merge(bounce_keys::routes())
        .merge(storage_switch::routes())
        .merge(linked_servers::routes())
        .merge(routing::routes())
}
