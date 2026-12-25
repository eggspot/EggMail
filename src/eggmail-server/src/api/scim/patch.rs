use serde::Deserialize;
use serde_json::{Map, Value};

use super::ScimError;

const MOST_OPERATIONS: usize = 1000;

#[derive(Deserialize)]
pub(super) struct PatchRequest {
    #[serde(rename = "Operations", alias = "operations")]
    operations: Vec<Operation>,
}

#[derive(Deserialize)]
struct Operation {
    op: String,
    path: Option<String>,
    value: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    Set,
    Add,
    Remove,
}

impl PatchRequest {
    pub(super) fn changes(self) -> Result<Vec<(Change, String, Value)>, ScimError> {
        if self.operations.len() > MOST_OPERATIONS {
            return Err(ScimError::invalid(format!("At most {MOST_OPERATIONS} operations.")));
        }

        let mut changes = Vec::new();
        for Operation { op, path, value } in self.operations {
            let change = match op.to_lowercase().as_str() {
                "replace" => Change::Set,
                "add" => Change::Add,
                "remove" => Change::Remove,
                other => return Err(ScimError::invalid(format!("'{other}' is not an operation."))),
            };
            match (path, value) {
                (Some(path), value) => changes.push((change, path.to_lowercase(), value.unwrap_or_default())),
                (None, Some(Value::Object(attributes))) => {
                    changes.extend(flattened(attributes).into_iter().map(|(name, value)| (change, name, value)));
                }
                (None, _) => return Err(ScimError::invalid("An operation needs a path or attributes.")),
            }
        }

        Ok(changes)
    }
}

fn flattened(attributes: Map<String, Value>) -> Vec<(String, Value)> {
    attributes.into_iter().map(|(name, value)| (name.to_lowercase(), value)).collect()
}

pub(super) fn flag(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::String(text) => text.to_lowercase().parse().ok(),
        _ => None,
    }
}

pub(super) fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}
