pub mod access;
pub mod activity;
pub mod endpoint;
pub mod metrics;
pub mod oauth;
pub mod organizing;
pub mod reading;
pub mod waiting;
pub mod writing;

use std::sync::Arc;

use axum::routing::get;
use axum::{Extension, Router};
use eggmail_mcp::tools::{MailTool, read_arguments};
use eggmail_mcp::{CallToolResult, CancellationToken, ContentBlock, JsonObject};
use http::Method;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::Api;
use super::authentication::AgentCaller;
use super::errors::{ApiError, whole_seconds};
use crate::mailboxes::mail_content::json_of;
use crate::settings::mcp::MCP_PATH;
use activity::ActivityNote;

pub type ToolAnswer = Result<Vec<ContentBlock>, ApiError>;

pub fn routes(api: &Arc<Api>) -> Router<Arc<Api>> {
    let tools = Arc::new(endpoint::tools_of(api));
    Router::new()
        .route("/mcp", get(endpoint::answer).post(endpoint::answer).delete(endpoint::answer))
        .layer(Extension(tools))
        .merge(oauth::routes(api))
}

pub struct AgentCall<'c> {
    api: &'c Arc<Api>,
    caller: AgentCaller,
    remote_address: Option<String>,
    cancelled: &'c CancellationToken,
    note: ActivityNote,
}

impl<'c> AgentCall<'c> {
    pub fn new(
        api: &'c Arc<Api>,
        caller: AgentCaller,
        remote_address: Option<String>,
        cancelled: &'c CancellationToken,
    ) -> Self {
        Self { api, caller, remote_address, cancelled, note: ActivityNote::default() }
    }

    pub async fn run(mut self, tool: MailTool, arguments: JsonObject) -> CallToolResult {
        let answer = self.answer(tool, arguments).await;
        let outcome = match &answer {
            Ok(_) => "done",
            Err(error) if error.cause.is_some() => "failed",
            Err(_) => "refused",
        };
        metrics::TOOL_CALLS.add_for(&[tool.name(), outcome], 1);
        if let Err(error) = &answer {
            self.note.refused_because(&error.detail);
        }

        self.record(tool).await;
        match answer {
            Ok(content) => CallToolResult::success(content),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(self.explained(&error))]),
        }
    }

    async fn answer(&mut self, tool: MailTool, arguments: JsonObject) -> ToolAnswer {
        self.caller.check_use_of(tool)?;
        match tool {
            MailTool::ListMailboxes => self.list_mailboxes(read(arguments)?).await,
            MailTool::SearchMessages => self.search_messages(read(arguments)?).await,
            MailTool::ReadThread => self.read_thread(read(arguments)?).await,
            MailTool::WaitForMessage => self.wait_for_message(read(arguments)?).await,
            MailTool::GetAttachment => self.get_attachment(read(arguments)?).await,
            MailTool::CreateDraft => self.create_draft(read(arguments)?).await,
            MailTool::Reply => {
                let fingerprint = writing::fingerprint_of(&arguments);
                Box::pin(self.reply(read(arguments)?, fingerprint)).await
            }
            MailTool::SendMessage => {
                let fingerprint = writing::fingerprint_of(&arguments);
                Box::pin(self.send_message(read(arguments)?, fingerprint)).await
            }
            MailTool::OrganizeMessages => self.organize_messages(read(arguments)?).await,
        }
    }

    fn explained(&self, error: &ApiError) -> String {
        let mut text = match error.fields.as_slice() {
            [] => error.detail.to_string(),
            fields => {
                let lines: Vec<_> = fields.iter().map(|field| format!("{}: {}", field.field, field.message)).collect();
                lines.join("\n")
            }
        };
        if let Some(wait) = error.retry_after {
            text.push_str(&format!(" Try again in {} seconds.", whole_seconds(wait)));
        }

        if error.cause.is_some() {
            let request_id = super::new_request_id();
            self.api.log_cause(error, &Method::POST, MCP_PATH, &request_id);
            text.push_str(&format!(" (request_id {request_id})"));
        }

        text
    }
}

fn read<T: DeserializeOwned>(arguments: JsonObject) -> Result<T, ApiError> {
    read_arguments(arguments).map_err(|problem| ApiError::invalid("arguments", problem))
}

fn told(value: &impl Serialize) -> ToolAnswer {
    Ok(vec![ContentBlock::text(json_of(value))])
}
