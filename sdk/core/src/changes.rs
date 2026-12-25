use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Label {
    pub id: String,
    pub keyword: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct Change {
    pub message_ids: Vec<String>,
    pub is_seen: Option<bool>,
    pub is_flagged: Option<bool>,
    pub move_to: Option<String>,
    pub add_labels: Vec<Label>,
    pub remove_labels: Vec<Label>,
    pub snooze_until: Option<String>,
    pub is_deletion: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeKind {
    Update,
    Snooze,
    Deletion,
}

impl Change {
    pub(crate) fn kind(&self) -> ChangeKind {
        if self.is_deletion {
            ChangeKind::Deletion
        } else if self.snooze_until.is_some() {
            ChangeKind::Snooze
        } else {
            ChangeKind::Update
        }
    }

    pub(crate) fn path(&self) -> &'static str {
        match self.kind() {
            ChangeKind::Update => "messages/update",
            ChangeKind::Snooze => "messages/snooze",
            ChangeKind::Deletion => "messages/delete",
        }
    }

    pub(crate) fn body(&self) -> Value {
        let mut body = Map::new();
        body.insert("messageIds".to_owned(), json!(self.message_ids));
        let ids = |labels: &[Label]| json!(labels.iter().map(|label| &label.id).collect::<Vec<_>>());
        let members = [
            ("isSeen", self.is_seen.map(Value::from)),
            ("isFlagged", self.is_flagged.map(Value::from)),
            ("moveToFolderId", self.move_to.clone().map(Value::from)),
            ("addLabelIds", (!self.add_labels.is_empty()).then(|| ids(&self.add_labels))),
            ("removeLabelIds", (!self.remove_labels.is_empty()).then(|| ids(&self.remove_labels))),
            ("until", self.snooze_until.clone().map(Value::from)),
        ];
        body.extend(members.into_iter().filter_map(|(name, value)| Some((name.to_owned(), value?))));
        Value::Object(body)
    }

    pub(crate) fn keywords_after(&self, before: &[String]) -> Vec<String> {
        let is_kept = |keyword: &&String| self.remove_labels.iter().all(|label| label.keyword != **keyword);
        let mut keywords: Vec<String> = before.iter().filter(is_kept).cloned().collect();
        for label in &self.add_labels {
            if !keywords.contains(&label.keyword) {
                keywords.push(label.keyword.clone());
            }
        }

        keywords
    }
}
