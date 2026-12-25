use std::sync::Arc;

use axum::Router;
use axum::routing::get;

use crate::api::Api;
use crate::api::answers::Answer;
use crate::api::call::Call;
use crate::api::compliance::entries;

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new().route("/audit", get(list))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let mut query = call.query();
    let tenant_id = query.id("tenantId");
    query.check()?;
    entries(&call, tenant_id).await
}
