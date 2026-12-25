use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

const UPLOADS_LAST_MS: i64 = 20 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum OriginalAction {
    Reply,
    Forward,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Original {
    pub id: String,
    pub action: OriginalAction,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct OutgoingAttachment {
    pub file_name: String,
    pub content_type: String,
    pub size: i64,
    pub file: Option<String>,
    pub message_id: Option<String>,
    pub section: Option<String>,
    pub content_id: Option<String>,
    pub upload_id: Option<String>,
    pub uploaded_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct Composition {
    pub from: Option<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub html: String,
    pub attachments: Vec<OutgoingAttachment>,
    pub original: Option<Original>,
    pub asks_for_receipt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OutgoingState {
    Editing,
    Waiting,
    Refused,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Outgoing {
    pub id: String,
    pub mailbox_id: String,
    pub composition: Composition,
    pub state: OutgoingState,
    pub leaves_at_ms: i64,
    pub problem: Option<crate::exchange::Problem>,
}

impl OutgoingState {
    pub(crate) fn to_number(self) -> i64 {
        match self {
            Self::Editing => 0,
            Self::Waiting => 1,
            Self::Refused => 2,
        }
    }

    pub(crate) fn of_number(number: i64) -> Self {
        match number {
            0 => Self::Editing,
            1 => Self::Waiting,
            _ => Self::Refused,
        }
    }
}

impl OutgoingAttachment {
    fn needs_upload(&self, now_ms: i64) -> bool {
        self.file.is_some() && (self.upload_id.is_none() || now_ms - self.uploaded_at_ms > UPLOADS_LAST_MS)
    }

    fn source(&self) -> Option<Value> {
        let mut source = match (&self.upload_id, &self.message_id, &self.section) {
            (Some(upload_id), ..) => json!({ "uploadId": upload_id }),
            (None, Some(message_id), Some(section)) => json!({ "messageId": message_id, "section": section }),
            _ => return None,
        };
        if let Some(content_id) = &self.content_id {
            source["contentId"] = json!(content_id);
        }

        Some(source)
    }
}

impl Composition {
    pub(crate) fn next_upload(&self, now_ms: i64) -> Option<usize> {
        self.attachments.iter().position(|attachment| attachment.needs_upload(now_ms))
    }

    pub(crate) fn body(&self, draft_id: Option<&str>) -> Value {
        let sources: Vec<Value> = self.attachments.iter().filter_map(OutgoingAttachment::source).collect();
        let mut body = Map::from_iter([
            ("to".to_owned(), json!(self.to)),
            ("cc".to_owned(), json!(self.cc)),
            ("bcc".to_owned(), json!(self.bcc)),
            ("subject".to_owned(), json!(self.subject)),
            ("html".to_owned(), json!(self.html)),
            ("attachments".to_owned(), json!(sources)),
            ("asksForReceipt".to_owned(), json!(self.asks_for_receipt)),
        ]);
        let members = [
            ("from", self.from.as_ref().map(|from| json!(from))),
            ("original", self.original.as_ref().map(|original| json!(original))),
            ("draftId", draft_id.map(|draft_id| json!(draft_id))),
        ];
        body.extend(members.into_iter().filter_map(|(name, value)| Some((name.to_owned(), value?))));
        Value::Object(body)
    }
}
