mod domain_settings;
mod messages;
mod routes;

use std::sync::Arc;

use axum::Router;
use serde::Serialize;

use super::Api;

#[derive(Serialize)]
struct WarningAnswer {
    code: &'static str,
    message: &'static str,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().merge(domain_settings::routes()).merge(routes::routes()).merge(messages::routes())
}
