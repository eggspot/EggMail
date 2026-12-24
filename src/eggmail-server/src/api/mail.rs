pub mod access;
pub mod agents;
pub mod app_passwords;
pub mod approvals;
pub mod attachments;
pub mod changes;
pub mod client_setup;
pub mod compose;
pub mod consent;
pub mod draft_state;
pub mod drafts;
pub mod events;
pub mod folders;
pub mod imports;
pub mod linked_servers;
pub mod mailboxes;
pub mod messages;
pub mod organizing;
pub mod search;
pub mod search_text;
pub mod sending;
pub mod summaries;
pub mod threads;
pub mod uploads;

use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, patch, post, put};

use super::Api;

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/mail/events", get(events::follow))
        .route("/mail/agents", get(agents::list).post(agents::create))
        .route("/mail/agents/{agentId}", patch(agents::change).delete(agents::remove))
        .route("/mail/agent-activity", get(agents::activity))
        .route("/mail/agent-consent", get(consent::show).post(consent::decide))
        .route("/mail/app-passwords", get(app_passwords::list).post(app_passwords::create))
        .route("/mail/app-passwords/{passwordId}", delete(app_passwords::remove))
        .route("/mail/link-requests/{code}", get(linked_servers::show_request).delete(linked_servers::refuse))
        .route("/mail/linked-servers", get(linked_servers::list).post(linked_servers::approve))
        .route("/mail/linked-servers/{serverId}", delete(linked_servers::remove))
        .route("/mail/mailboxes", get(mailboxes::list))
        .route("/mail/mailboxes/{id}", get(mailboxes::show))
        .route("/mail/mailboxes/{id}/members", get(mailboxes::members))
        .route("/mail/mailboxes/{id}/signature", get(mailboxes::signature).put(mailboxes::set_signature))
        .route("/mail/mailboxes/{id}/client-settings", get(client_setup::show))
        .route("/mail/mailboxes/{id}/apple-profile", get(client_setup::download_profile))
        .route("/mail/mailboxes/{id}/contacts", get(mailboxes::contacts))
        .route("/mail/mailboxes/{id}/changes", get(changes::since))
        .route("/mail/mailboxes/{id}/folders", get(folders::list).post(folders::create))
        .route("/mail/mailboxes/{id}/folders/{folderId}", patch(folders::rename).delete(folders::remove))
        .route("/mail/mailboxes/{id}/folders/{folderId}/empty", post(folders::empty))
        .route("/mail/mailboxes/{id}/threads", get(threads::list))
        .route("/mail/mailboxes/{id}/threads/{threadId}", get(threads::show))
        .route("/mail/mailboxes/{id}/messages", get(search::find))
        .route("/mail/mailboxes/{id}/messages/update", post(organizing::update))
        .route("/mail/mailboxes/{id}/messages/delete", post(organizing::delete))
        .route("/mail/mailboxes/{id}/messages/{messageId}", get(messages::show))
        .route("/mail/mailboxes/{id}/messages/{messageId}/raw", get(messages::raw))
        .route("/mail/mailboxes/{id}/messages/{messageId}/attachments/{section}", get(messages::attachment))
        .route("/mail/mailboxes/{id}/drafts", post(drafts::create))
        .route("/mail/mailboxes/{id}/drafts/{messageId}", put(drafts::replace))
        .route("/mail/mailboxes/{id}/uploads", post(uploads::add))
        .route("/mail/mailboxes/{id}/uploads/{uploadId}", delete(uploads::remove))
        .route("/mail/mailboxes/{id}/send", post(sending::send))
        .route("/mail/mailboxes/{id}/approvals", get(approvals::list))
        .route("/mail/mailboxes/{id}/approvals/{approvalId}/send", post(approvals::send))
        .route("/mail/mailboxes/{id}/approvals/{approvalId}/discard", post(approvals::discard))
        .route("/mail/mailboxes/{id}/imports", get(imports::list).post(imports::create))
        .route("/mail/mailboxes/{id}/imports/microsoft", post(imports::microsoft::start))
        .route("/mail/mailboxes/{id}/imports/{importId}", get(imports::show))
        .route("/mail/mailboxes/{id}/imports/{importId}/content", put(imports::add_part))
        .route("/mail/mailboxes/{id}/imports/{importId}/pause", post(imports::pause))
        .route("/mail/mailboxes/{id}/imports/{importId}/resume", post(imports::resume))
        .route("/mail/mailboxes/{id}/imports/{importId}/cancel", post(imports::cancel))
        .route("/mail/mailboxes/{id}/imports/{importId}/run-again", post(imports::run_again))
        .route("/mail/mailboxes/{id}/imports/{importId}/finish", post(imports::finish))
        .route("/mail/imports/microsoft/callback", get(imports::microsoft::finish))
}
