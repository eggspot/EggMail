use eggmail_storage::records::UserPreference;
use serde::{Deserialize, Serialize};

pub const UNDO_SECONDS: [u32; 5] = [0, 5, 10, 20, 30];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Notifies {
    #[default]
    Inbox,
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadReceipts {
    #[default]
    Ask,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirstWeekday {
    #[default]
    Monday,
    Sunday,
    Saturday,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersonPreferences {
    pub undo_seconds: u32,
    pub notifies: Notifies,
    pub read_receipts: ReadReceipts,
    pub week_starts_on: FirstWeekday,
}

impl Default for PersonPreferences {
    fn default() -> Self {
        Self {
            undo_seconds: 5,
            notifies: Notifies::default(),
            read_receipts: ReadReceipts::default(),
            week_starts_on: FirstWeekday::default(),
        }
    }
}

impl PersonPreferences {
    pub fn of(stored: Option<&UserPreference>) -> Self {
        stored.and_then(|stored| serde_json::from_str(&stored.value_json).ok()).unwrap_or_default()
    }
}
