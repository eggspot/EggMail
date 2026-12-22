use std::path::PathBuf;

use eggmail_storage::records::SwitchState;
use serde::{Deserialize, Serialize};

use crate::requests::SwitchMode;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Detail {
    pub mode: SwitchMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle: Option<PathBuf>,
    pub skips_history: bool,
    pub copies_history_after_activation: bool,
    pub is_activated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Detail {
    pub(super) fn of(state: Option<&SwitchState>) -> Self {
        let json = state.and_then(|state| state.detail.as_deref()).unwrap_or("{}");
        serde_json::from_str(json).unwrap_or_else(|_| Self { note: Some(json.to_owned()), ..Self::default() })
    }

    pub(super) fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            let without_bundle = Self { bundle: None, ..self.clone() };
            serde_json::to_string(&without_bundle).unwrap_or_default()
        })
    }
}
