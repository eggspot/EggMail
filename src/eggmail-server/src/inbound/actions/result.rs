use std::borrow::Cow;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::BoxFuture;
use eggmail_storage::StorageError;
use eggmail_storage::records::{InboundMessage, InboundRoute};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionResult {
    Delivered,
    Forwarded(Uuid),
    NothingToDo(&'static str),
    Retry { error: Cow<'static, str>, extra_delay: Duration },
    Failed(&'static str),
}

impl ActionResult {
    pub fn retry(error: impl Into<Cow<'static, str>>) -> Self {
        Self::Retry { error: error.into(), extra_delay: Duration::ZERO }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Retry { error, .. } => Some(error),
            Self::Failed(error) => Some(error),
            Self::Delivered | Self::Forwarded(_) | Self::NothingToDo(_) => None,
        }
    }

    pub fn note(&self) -> Option<&'static str> {
        match self {
            Self::NothingToDo(note) => Some(note),
            _ => None,
        }
    }

    pub fn forward_message_id(&self) -> Option<Uuid> {
        match self {
            Self::Forwarded(message_id) => Some(*message_id),
            _ => None,
        }
    }
}

pub trait ForwardAction: Send + Sync {
    fn forward<'a>(
        &'a self,
        message: &'a InboundMessage,
        route: &'a InboundRoute,
        raw: &'a Bytes,
    ) -> BoxFuture<'a, Result<ActionResult, StorageError>>;
}
