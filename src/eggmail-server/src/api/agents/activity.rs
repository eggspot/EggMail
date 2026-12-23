use eggmail_core::ids;
use eggmail_core::log::LogLevel;
use eggmail_mcp::tools::MailTool;
use eggmail_storage::records::AgentActivity;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::AgentCall;
use crate::api::LOG_SOURCE;
use crate::mailboxes::mail_content::json_of;
use crate::mailboxes::visible_text::first_chars;

const LONGEST_TEXT: usize = 200;
const MOST_LISTED: usize = 5;

#[derive(Debug, Default)]
pub struct ActivityNote {
    pub mailbox_id: Option<Uuid>,
    detail: Map<String, Value>,
    is_refused: bool,
    is_not_worth_keeping: bool,
}

impl ActivityNote {
    pub fn text(&mut self, name: &str, text: &str) {
        let (text, _) = first_chars(text.to_owned(), LONGEST_TEXT);
        if !text.is_empty() {
            self.detail.insert(name.to_owned(), text.into());
        }
    }

    pub fn list(&mut self, name: &str, texts: &[String]) {
        let shown = texts.iter().take(MOST_LISTED).map(|text| Value::from(first_chars(text.clone(), LONGEST_TEXT).0));
        self.detail.insert(name.to_owned(), shown.collect());
        if texts.len() > MOST_LISTED {
            self.count("more", texts.len() - MOST_LISTED);
        }
    }

    pub fn count(&mut self, name: &str, count: usize) {
        self.detail.insert(name.to_owned(), count.into());
    }

    pub fn refused_because(&mut self, reason: &str) {
        self.is_refused = true;
        self.text("reason", reason);
    }

    pub fn nothing_happened(&mut self) {
        self.is_not_worth_keeping = true;
    }
}

impl AgentCall<'_> {
    pub(super) async fn record(&self, tool: MailTool) {
        let note = &self.note;
        if note.is_not_worth_keeping && !note.is_refused {
            return;
        }

        let now = self.api.clock.now();
        let activity = AgentActivity {
            agent_connection_id: self.caller.connection.id,
            id: ids::new_id_at(now),
            mailbox_id: note.mailbox_id,
            at: now,
            action: tool.name().to_owned(),
            detail: (!note.detail.is_empty()).then(|| json_of(&note.detail)),
            refused: note.is_refused,
        };
        if let Err(error) = self.api.storage.mail.add_agent_activity(activity).await {
            let message = "what an AI connection did could not be written down";
            self.api.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }
}
