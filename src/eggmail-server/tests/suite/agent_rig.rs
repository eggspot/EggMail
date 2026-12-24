use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{MailFolderRole, MailMessage};
use http::Method;
use serde_json::{Value, json};

use crate::api_mail::MailRig;
use crate::api_rig::{Answer, ApiSetup, Client, items_of, text_of, texts_of, with_settings};
use crate::stores::TestStore;

pub(crate) const MCP: &str = "/mcp";
pub(crate) const SITE: &str = "https://mail.example.com";
pub(crate) const AGENTS: &str = "/api/v1/mail/agents";
pub(crate) const ACTIVITY: &str = "/api/v1/mail/agent-activity";
pub(crate) const PROTOCOL_VERSION: &str = "2025-11-25";

pub(crate) struct Agent {
    pub(crate) id: String,
    pub(crate) client: Client,
}

#[derive(Debug)]
pub(crate) struct ToolResult {
    pub(crate) is_error: bool,
    pub(crate) text: String,
    pub(crate) value: Value,
    pub(crate) content: Vec<Value>,
}

pub(crate) fn with_site() -> ApiSetup {
    with_settings(&[("Dashboard:PublicUrl", SITE)])
}

pub(crate) fn with_members(mut value: Value, members: Value) -> Value {
    let Value::Object(members) = members else {
        panic!("{members} is not an object");
    };
    value.as_object_mut().expect("an object").extend(members);
    value
}

impl MailRig {
    pub(crate) async fn with_agents(store: TestStore) -> Self {
        Self::with(store, with_site()).await
    }

    pub(crate) fn grant(&self, members: Value) -> Value {
        let mailbox = eggmail_core::ids::compact(self.mailbox.id);
        with_members(json!({ "name": "Assistant", "mailboxIds": [mailbox] }), members)
    }

    pub(crate) async fn agent(&self, members: Value) -> Agent {
        let created = self.anna.post(AGENTS, self.grant(members)).await.is_created();
        Agent { id: created.id(), client: self.anonymous().with_key(created.string("key")) }
    }

    pub(crate) async fn change_agent(&self, agent: &Agent, members: Value) {
        self.anna.patch(&format!("{AGENTS}/{}", agent.id), members).await.is_ok();
    }

    pub(crate) async fn end(&self, agent: &Agent) {
        self.anna.delete(&format!("{AGENTS}/{}", agent.id)).await.has_no_content();
    }

    pub(crate) async fn activities(&self) -> Vec<Value> {
        self.anna.get(ACTIVITY).await.is_ok().items().to_vec()
    }

    pub(crate) async fn approvals(&self) -> Vec<Value> {
        self.get("/approvals").await.is_ok().items().to_vec()
    }

    pub(crate) async fn sent_mail(&self) -> Vec<MailMessage> {
        self.mail(MailFolderRole::Sent).await
    }

    pub(crate) async fn nothing_was_sent(&self) {
        assert!(self.sent_mail().await.is_empty(), "nothing is in the Sent folder");
        assert!(self.claim_deliveries().await.is_empty(), "nothing is queued");
    }
}

impl Client {
    pub(crate) async fn ask_mcp(&self, method: &str, parameters: Value) -> Answer {
        let client = self.clone().with("Accept", "application/json, text/event-stream");
        let client = client.with("MCP-Protocol-Version", PROTOCOL_VERSION).with("Host", "mail.example.com");
        let question = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": parameters });
        client.send_json(Method::POST, MCP, &question.to_string()).await
    }

    pub(crate) async fn tool_names(&self) -> Vec<String> {
        let answer = self.ask_mcp("tools/list", json!({})).await.is_ok();
        texts_of(items_of(&answer["result"]["tools"]), "name").into_iter().map(str::to_owned).collect()
    }

    pub(crate) async fn is_no_agent(&self) {
        self.ask_mcp("tools/list", json!({})).await.is_problem(ErrorCode::Unauthorized);
    }
}

impl Agent {
    pub(crate) async fn call(&self, tool: &str, arguments: Value) -> ToolResult {
        let answer = self.client.ask_mcp("tools/call", json!({ "name": tool, "arguments": arguments })).await.is_ok();
        let result = &answer["result"];
        let content = items_of(&result["content"]).to_vec();
        let text = content.first().map(|first| text_of(&first["text"]).to_owned()).unwrap_or_default();
        ToolResult {
            is_error: result["isError"] == true,
            value: serde_json::from_str(&text).unwrap_or_default(),
            text,
            content,
        }
    }
}

#[expect(clippy::wrong_self_convention, reason = "the answer is checked and handed on")]
impl ToolResult {
    #[track_caller]
    pub(crate) fn is_done(self) -> Value {
        assert!(!self.is_error, "{}", self.text);
        self.value
    }

    #[track_caller]
    pub(crate) fn is_refused(self, reason: &str) -> String {
        assert!(self.is_error, "{} was not refused", self.text);
        assert!(self.text.contains(reason), "{}", self.text);
        self.text
    }
}
