use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::transfer::StorageTransfer;
use uuid::Uuid;

use crate::error::Result;

const LOG_SOURCE: &str = "switch";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartMode {
    #[default]
    Normal,
    Draining,
    Restricted,
    Fenced,
}

impl StartMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Draining => "Draining",
            Self::Restricted => "Restricted",
            Self::Fenced => "Fenced",
        }
    }

    pub fn accepts_mail(self) -> bool {
        self == Self::Normal
    }

    pub fn delivers_mail(self) -> bool {
        matches!(self, Self::Normal | Self::Draining)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StartDecision {
    pub mode: StartMode,
    pub banner: Option<String>,
    pub switch: Option<SwitchState>,
    pub has_activated_target: bool,
}

pub async fn decide(transfer: &StorageTransfer, clock: &dyn Clock, log: &dyn MtaLog) -> Result<StartDecision> {
    if let Some(active) = transfer.activate_confirmed_target(clock.now()).await? {
        let message = format!(
            "backend switch {}: the target was confirmed; it is now Active and starts accepting and dispatching (queued \
             mail that moved with the switch is dispatched now)",
            active.switch_id
        );
        log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
        return Ok(StartDecision { switch: Some(active), has_activated_target: true, ..StartDecision::default() });
    }

    let Some(state) = transfer.state().await? else {
        return Ok(StartDecision::default());
    };
    let Some((mode, banner)) = restriction_of(&state) else {
        return Ok(StartDecision { switch: Some(state), ..StartDecision::default() });
    };
    log.write(LogLevel::Warning, LOG_SOURCE, &banner, None);
    Ok(StartDecision { mode, banner: Some(banner), switch: Some(state), has_activated_target: false })
}

fn restriction_of(state: &SwitchState) -> Option<(StartMode, String)> {
    let id: Uuid = state.switch_id;
    let stage = state.stage.name();
    let (mode, situation) = match (state.role, state.stage) {
        (SwitchRole::Source | SwitchRole::Target, SwitchStage::Active) => return None,
        (SwitchRole::Source, SwitchStage::Draining) => (
            StartMode::Draining,
            format!(
                "Backend switch {id} is draining this instance: it does not accept mail and delivers what is queued; it \
                 is fenced when the queue is empty."
            ),
        ),
        (SwitchRole::Source, SwitchStage::Quiescing) => (
            StartMode::Restricted,
            format!(
                "Backend switch {id} was quiescing this instance when it stopped: it neither accepts nor dispatches. \
                 Continue the switch or roll it back (mta migrate-storage rollback)."
            ),
        ),
        (SwitchRole::Source, SwitchStage::Fenced) => (
            StartMode::Fenced,
            format!(
                "This instance is the fenced source of backend switch {id}: it is read-only and neither accepts nor \
                 dispatches mail, so nothing is sent twice. Mail is handled by the new backend. Roll the switch back \
                 (mta migrate-storage rollback) to resume this instance, or finalize it."
            ),
        ),
        (SwitchRole::Source, SwitchStage::Finalized) => (
            StartMode::Fenced,
            format!(
                "This instance is the finalized source of backend switch {id}: the old data is kept but mail is handled \
                 by the new backend. Point the deployment at the new backend."
            ),
        ),
        (SwitchRole::Target, SwitchStage::Importing | SwitchStage::Verified) => (
            StartMode::Restricted,
            format!(
                "Backend switch {id}: this storage is the target and is {stage}. It neither accepts nor dispatches mail \
                 until the switch is confirmed and activated."
            ),
        ),
        (role, _) => (
            StartMode::Restricted,
            format!("Backend switch {id}: unexpected state {}/{stage}; starting restricted.", role.name()),
        ),
    };
    Some((mode, situation))
}
