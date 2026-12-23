#[cfg(test)]
mod tests;

use eggmail_core::EmailAddress;
use eggmail_core::timestamps;
use eggmail_storage::records::{SentMailOutcome, SentMailState};
use serde::{Deserialize, Serialize};

const MAX_REASON_CHARS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SentDelivery {
    pub is_queued: bool,
    pub recipients: Vec<RecipientDelivery>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RecipientDelivery {
    pub address: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SentState {
    Sending,
    Queued,
    Delayed,
    Delivered,
    PartlyDelivered,
    Failed,
}

impl SentState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Sending => "sending",
            Self::Queued => "queued",
            Self::Delayed => "delayed",
            Self::Delivered => "delivered",
            Self::PartlyDelivered => "partly_delivered",
            Self::Failed => "failed",
        }
    }
}

impl RecipientDelivery {
    pub fn of(outcome: &SentMailOutcome) -> Self {
        Self {
            address: outcome.recipient.clone().unwrap_or_default(),
            state: outcome.state.name().to_owned(),
            at: Some(timestamps::iso_milliseconds(outcome.at)),
            code: outcome.smtp_code,
            status: outcome.enhanced_code.clone(),
            reason: outcome.message.as_deref().map(|reason| reason.chars().take(MAX_REASON_CHARS).collect()),
        }
    }

    fn progress(&self) -> SentMailState {
        SentMailState::of_name(&self.state).unwrap_or(SentMailState::Queued)
    }
}

impl SentDelivery {
    pub fn starting(recipients: &[EmailAddress]) -> Self {
        let waiting = |recipient: &EmailAddress| RecipientDelivery {
            address: recipient.as_str().to_owned(),
            state: SentMailState::Queued.name().to_owned(),
            ..RecipientDelivery::default()
        };
        Self { is_queued: false, recipients: recipients.iter().map(waiting).collect() }
    }

    pub fn of_json(json: Option<&str>) -> Self {
        json.and_then(|json| serde_json::from_str(json).ok()).unwrap_or_default()
    }

    pub fn apply(&mut self, outcome: &SentMailOutcome) {
        self.is_queued = true;
        let Some(address) = &outcome.recipient else {
            return;
        };
        let known = self.recipients.iter_mut().find(|recipient| recipient.address.eq_ignore_ascii_case(address));
        match known {
            None => self.recipients.push(RecipientDelivery::of(outcome)),
            Some(known) if rank(outcome.state) > rank(known.progress()) => {
                let address = std::mem::take(&mut known.address);
                *known = RecipientDelivery { address, ..RecipientDelivery::of(outcome) };
            }
            Some(_) => {}
        }
    }

    pub fn state(&self) -> SentState {
        if !self.is_queued {
            return SentState::Sending;
        }

        let any = |matches: fn(SentMailState) -> bool| {
            self.recipients.iter().any(|recipient| matches(recipient.progress()))
        };
        let is_delivered = any(|state| state == SentMailState::Delivered);
        let is_failed = any(|state| state.is_failure() || state == SentMailState::Cancelled);
        if any(|state| state == SentMailState::Deferred) {
            SentState::Delayed
        } else if any(|state| !state.is_final()) {
            SentState::Queued
        } else if is_failed && is_delivered {
            SentState::PartlyDelivered
        } else if is_failed {
            SentState::Failed
        } else {
            SentState::Delivered
        }
    }
}

fn rank(state: SentMailState) -> u8 {
    match state {
        SentMailState::Queued => 0,
        SentMailState::Deferred => 1,
        SentMailState::Delivered => 2,
        SentMailState::Failed | SentMailState::Expired | SentMailState::Suppressed | SentMailState::Cancelled => 3,
    }
}
