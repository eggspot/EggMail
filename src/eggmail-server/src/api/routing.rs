mod patterns;
mod relay_routes;
mod tls_policies;

use std::sync::Arc;

use axum::Router;
use eggmail_storage::StorageError;
use eggmail_storage::records::{RelayRoute, TlsPolicy};

use super::Api;

struct Routing {
    routes: Vec<RelayRoute>,
    policies: Vec<TlsPolicy>,
}

impl Routing {
    async fn load(api: &Api) -> Result<Self, StorageError> {
        let config = &api.storage.config;
        Ok(Self { routes: config.relay_routes().await?, policies: config.tls_policies().await? })
    }
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().merge(relay_routes::routes()).merge(tls_policies::routes())
}
