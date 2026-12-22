use std::sync::{PoisonError, RwLock};

use uuid::Uuid;

use crate::error::{Result, StorageError, StorageErrorKind};
use crate::records::{SwitchRole, SwitchStage, SwitchState};

#[derive(Debug, Default)]
pub struct SwitchGate {
    closed: RwLock<Option<ClosedGate>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClosedGate {
    switch_id: Uuid,
    reason: String,
}

impl SwitchGate {
    pub fn apply(&self, state: Option<&SwitchState>) {
        let closed = state
            .and_then(|state| Some(ClosedGate { switch_id: state.switch_id, reason: reason_to_close(state)? }));
        *self.closed.write().unwrap_or_else(PoisonError::into_inner) = closed;
    }

    pub fn is_closed(&self) -> bool {
        self.closed.read().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    pub fn reason(&self) -> Option<String> {
        self.closed.read().unwrap_or_else(PoisonError::into_inner).as_ref().map(|closed| closed.reason.clone())
    }

    pub fn switch_id(&self) -> Option<Uuid> {
        self.closed.read().unwrap_or_else(PoisonError::into_inner).as_ref().map(|closed| closed.switch_id)
    }

    pub fn require_open(&self) -> Result<()> {
        self.reason().map_or(Ok(()), |reason| Err(StorageError::new(StorageErrorKind::Fenced, reason)))
    }
}

pub fn reason_to_close(state: &SwitchState) -> Option<String> {
    let id = state.switch_id;
    match (state.role, state.stage) {
        (SwitchRole::Source, SwitchStage::Fenced) => Some(format!(
            "This store is the fenced source of backend switch {id}; it neither accepts nor dispatches mail. Finish \
             the switch, or roll it back to resume this store."
        )),
        (SwitchRole::Source, SwitchStage::Finalized) => Some(format!(
            "This store is the finalized source of backend switch {id}; mail is handled by the new backend."
        )),
        (SwitchRole::Target, SwitchStage::Importing | SwitchStage::Verified | SwitchStage::Confirmed) => Some(format!(
            "This store is the target of backend switch {id} ({}); it neither accepts nor dispatches mail until the \
             switch is activated.",
            state.stage.name()
        )),
        _ => None,
    }
}
