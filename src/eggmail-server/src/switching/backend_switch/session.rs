use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::{AbortSwitch, Clock, ids, timestamps};
use eggmail_storage::records::SwitchStage;
use eggmail_storage_portability::{
    Activation, BundleAccess, ImportOptions, ImportScope, Progress, Result, StartRequest, SwitchEngine, SwitchMode,
    VerifyReport,
};
use time::OffsetDateTime;
use tokio::time::sleep;
use uuid::Uuid;

use super::OpenTarget;
use super::report::{cutover_of, progress_of, verification_of};
use crate::storage_switch::{SwitchDirection, SwitchRequest, SwitchStatus};
use crate::switching::store::SwitchStore;

const TIME_BETWEEN_DRAIN_CHECKS: Duration = Duration::from_secs(1);
const MOST_PROBLEMS_NAMED: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Draining,
    Quiescing,
    Exporting,
    Importing,
    Verifying,
    Verified,
    Confirmed,
    Active,
    Failed,
    RolledBack,
}

impl Phase {
    pub(super) fn is_moving_data(self) -> bool {
        matches!(self, Self::Draining | Self::Quiescing | Self::Exporting | Self::Importing | Self::Verifying)
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Draining => "draining",
            Self::Quiescing => "quiescing",
            Self::Exporting => "exporting",
            Self::Importing => "importing",
            Self::Verifying => "verifying",
            Self::Verified => "verified",
            Self::Confirmed => "confirmed",
            Self::Active => "active",
            Self::Failed => "failed",
            Self::RolledBack => "rolled_back",
        }
    }
}

pub(super) struct Session {
    switch_id: Uuid,
    mode: SwitchMode,
    includes_history: bool,
    include: Vec<&'static str>,
    direction: SwitchDirection,
    is_held_by_deployment: bool,
    started_at: OffsetDateTime,
    clock: Arc<dyn Clock>,
    target: SwitchStore,
    engine: SwitchEngine,
    stop: AbortSwitch,
    situation: Mutex<Situation>,
}

struct Situation {
    phase: Phase,
    progress: Option<Progress>,
    verified: Option<(VerifyReport, OffsetDateTime)>,
    activation: Option<Activation>,
    problem: Option<String>,
    updated_at: OffsetDateTime,
}

impl Session {
    pub(super) fn new(
        switch_id: Uuid,
        request: &SwitchRequest,
        direction: SwitchDirection,
        target: OpenTarget,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let parts = [(request.includes_queue, "queue"), (request.includes_history, "history")];
        let situation = Situation {
            phase: match request.mode {
                SwitchMode::Drain => Phase::Draining,
                SwitchMode::Quiesce => Phase::Quiescing,
            },
            progress: None,
            verified: None,
            activation: None,
            problem: None,
            updated_at: clock.now(),
        };
        Self {
            switch_id,
            mode: request.mode,
            includes_history: request.includes_history,
            include: parts.into_iter().filter_map(|(is_included, part)| is_included.then_some(part)).collect(),
            direction,
            is_held_by_deployment: target.is_held_by_deployment,
            started_at: situation.updated_at,
            clock,
            target: target.store,
            engine: target.engine,
            stop: AbortSwitch::default(),
            situation: Mutex::new(situation),
        }
    }

    pub(super) fn switch_id(&self) -> Uuid {
        self.switch_id
    }

    pub(super) fn engine(&self) -> &SwitchEngine {
        &self.engine
    }

    pub(super) fn phase(&self) -> Phase {
        self.situation().phase
    }

    pub(super) fn cancel(&self) {
        self.stop.abort();
    }

    pub(super) async fn close_target(&self) {
        self.target.close().await;
    }

    pub(super) fn enter(&self, phase: Phase) {
        let mut situation = self.situation();
        situation.phase = phase;
        situation.updated_at = self.clock.now();
        if phase == Phase::RolledBack {
            situation.problem = None;
        }
    }

    pub(super) fn note_activation(&self, activation: Activation) {
        self.situation().activation = Some(activation);
        self.enter(Phase::Active);
    }

    pub(super) async fn run(&self, start: StartRequest, bundle: BundleAccess) {
        let move_everything = Box::pin(self.move_everything(start, bundle));
        let problem = match self.stop.signal().unless_requested(move_everything).await {
            None => "The switch was cancelled.".to_owned(),
            Some(Err(error)) => error.to_string(),
            Some(Ok(report)) => {
                let problems = report.problems.iter().take(MOST_PROBLEMS_NAMED).cloned().collect::<Vec<_>>();
                let is_ok = report.is_ok();
                self.situation().verified = Some((report, self.clock.now()));
                if is_ok {
                    return self.enter(Phase::Verified);
                }

                format!("Verification found problems: {}", problems.join("; "))
            }
        };
        self.situation().problem = Some(problem);
        self.enter(Phase::Failed);
    }

    async fn move_everything(&self, start: StartRequest, bundle: BundleAccess) -> Result<VerifyReport> {
        let observer = |progress: &Progress| {
            let mut situation = self.situation();
            situation.progress = Some(progress.clone());
            situation.updated_at = self.clock.now();
        };
        let mut status = self.engine.start(&start, &observer).await?;
        while status.source == Some(SwitchStage::Draining) {
            sleep(TIME_BETWEEN_DRAIN_CHECKS).await;
            status = self.engine.advance().await?;
        }

        self.enter(Phase::Exporting);
        self.engine.export(&bundle, !self.includes_history, &observer).await?;
        self.enter(Phase::Importing);
        let scope = if self.includes_history { ImportScope::All } else { ImportScope::WithoutHistory };
        let options = ImportOptions { scope, accepts_unprotected_target: start.accepts_unprotected_target };
        self.engine.import(&bundle, options, &observer).await?;
        self.enter(Phase::Verifying);
        self.engine.verify(&bundle, &observer).await
    }

    pub(super) fn status(&self) -> SwitchStatus {
        let situation = self.situation();
        let is_patch = matches!(situation.activation, Some(Activation::CutoverPatch { .. }));
        SwitchStatus {
            switch_id: Some(ids::compact(self.switch_id)),
            direction: Some(self.direction),
            mode: Some(self.mode.name()),
            include: Some(self.include.clone()),
            progress: situation.progress.as_ref().map(|progress| progress_of(situation.phase, progress)),
            verify_report: situation.verified.as_ref().map(|(report, at)| verification_of(report, *at)),
            cutover_patch: situation.activation.as_ref().map(cutover_of),
            orchestrator_managed: self.is_held_by_deployment || is_patch,
            started_at: Some(timestamps::iso_milliseconds(self.started_at)),
            updated_at: Some(timestamps::iso_milliseconds(situation.updated_at)),
            error: situation.problem.clone(),
            ..SwitchStatus::in_state(situation.phase.name())
        }
    }

    fn situation(&self) -> MutexGuard<'_, Situation> {
        self.situation.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
