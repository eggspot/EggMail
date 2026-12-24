use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get};

use crate::api::Api;
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::gateway::remove_link;
use crate::api::mail::linked_servers::{answers_of, find, unknown_server};

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new().route("/linked-servers", get(list)).route("/linked-servers/{serverId}", delete(remove))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let links = call.api.storage.config.gateway_links().await?;
    answers::ok(&Listing { items: answers_of(&call.api, links).await?, next_cursor: None })
}

async fn remove(call: Call) -> Answer {
    let admin = call.admin().await?;
    let link = find(&call).await?.ok_or_else(unknown_server)?;
    if !remove_link(&call.api, &link, &admin.label()).await? {
        return Err(unknown_server());
    }

    answers::no_content()
}
