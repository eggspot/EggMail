use std::path::Path;

use eggmail_core::{LogLevel, ids};
use eggmail_storage::Part;
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::transfer::StorageTransfer;
use uuid::Uuid;

use super::detail::Detail;
use super::export::finished;
use super::SwitchEngine;
use crate::activation::{Activation, ActivationRequest};
use crate::bundle::{BundleReader, FileKind};
use crate::error::{PortabilityError, Result};
use crate::files::{in_background, unusable};
use crate::requests::{Observer, Progress, StartRequest, SwitchMode, SwitchStatus};

impl SwitchEngine {
    pub async fn start(&self, request: &StartRequest, observer: Observer<'_>) -> Result<SwitchStatus> {
        self.run("start", self.start_now(request, observer)).await
    }

    async fn start_now(&self, request: &StartRequest, observer: Observer<'_>) -> Result<SwitchStatus> {
        let report = self.preflight(request).await?;
        if !report.can_proceed() {
            return Err(PortabilityError::failed_preflight(report));
        }

        let switch_id = request.switch_id.unwrap_or_else(|| ids::new_id_at(self.services.clock.now()));
        let detail = Detail {
            mode: request.mode,
            bundle: request.bundle.clone(),
            skips_history: request.skips_history,
            copies_history_after_activation: request.copies_history_after_activation,
            ..Detail::default()
        };
        let (stage, stopped, done) = match request.mode {
            SwitchMode::Drain => (SwitchStage::Draining, "Stopped accepting; draining the queue", "Draining"),
            SwitchMode::Quiesce => (SwitchStage::Quiescing, "Stopped accepting; finishing deliveries", "Fenced"),
        };
        let transfer = &self.source()?.storage.transfer;
        transfer.set_state(&self.state(switch_id, SwitchRole::Source, stage, &detail)).await?;
        let host = &self.services.host;
        host.stop_accepting();
        let message = stopped.to_owned();
        self.report(observer, Progress { phase: "start", table: None, done: 0, total: 1, message })?;
        if request.mode == SwitchMode::Quiesce {
            host.pause_dispatch();
            host.finish_deliveries(request.quiesce_timeout).await.map_err(|error| {
                PortabilityError::failed(format!("The deliveries in progress could not be finished: {error}"))
                    .caused_by(error)
            })?;
            if !self.fence(switch_id, SwitchStage::Quiescing, &detail).await? {
                return Err(PortabilityError::refused("The switch was called off while the deliveries were finishing."));
            }
        }

        self.report(observer, finished("start", done.to_owned()))?;
        self.status().await
    }

    pub async fn advance(&self) -> Result<SwitchStatus> {
        self.fence_when_drained().await?;
        self.status().await
    }

    pub(super) async fn fence_when_drained(&self) -> Result<bool> {
        let storage = &self.source()?.storage;
        let Some(state) = storage.transfer.state().await?.filter(|state| state.role == SwitchRole::Source) else {
            return Ok(false);
        };
        if state.stage != SwitchStage::Draining {
            return Ok(state.stage == SwitchStage::Fenced);
        }

        let queue = storage.queue.statistics().await?;
        if queue.queued + queue.leased + queue.deferred > 0 {
            return Ok(false);
        }

        self.fence(state.switch_id, SwitchStage::Draining, &Detail::of(Some(&state))).await
    }

    async fn fence(&self, switch_id: Uuid, from: SwitchStage, detail: &Detail) -> Result<bool> {
        let storage = &self.source()?.storage;
        storage.statistics.flush().await?;
        let fenced = self.state(switch_id, SwitchRole::Source, SwitchStage::Fenced, detail);
        if !storage.transfer.advance_state(&fenced, from).await? {
            return Ok(false);
        }

        self.services.host.pause_dispatch();
        self.log(
            LogLevel::Warning,
            &format!(
                "source fenced for backend switch {switch_id}: it neither accepts nor dispatches until the switch is \
                 rolled back or finalized"
            ),
        );
        Ok(true)
    }

    pub async fn confirm(&self) -> Result<SwitchStatus> {
        self.run("confirm", async {
            let transfer = &self.target()?.storage.transfer;
            let state = self.require_state(transfer, SwitchRole::Target, &[SwitchStage::Verified]).await?;
            transfer.set_state(&self.changed(state, SwitchStage::Confirmed)).await?;
            self.status().await
        })
        .await
    }

    pub async fn activate(&self) -> Result<Activation> {
        self.run("activate", async {
            let (source, target) = (&self.source()?.storage, &self.target()?.storage);
            let confirmed = self.require_state(&target.transfer, SwitchRole::Target, &[SwitchStage::Confirmed]).await?;
            let fenced = self.require_state(&source.transfer, SwitchRole::Source, &[SwitchStage::Fenced]).await?;
            if fenced.switch_id != confirmed.switch_id {
                return Err(PortabilityError::refused(format!(
                    "The source belongs to switch {}, the target to {}.",
                    fenced.switch_id, confirmed.switch_id
                )));
            }

            let activator = self.services.activator.as_ref().ok_or_else(|| {
                PortabilityError::refused("Activation is not available here: nothing can write the storage pointer.")
            })?;
            let detail = Detail { is_activated: true, ..Detail::of(Some(&fenced)) };
            let request = ActivationRequest {
                switch_id: fenced.switch_id,
                source: source.options(),
                target: target.options(),
            };
            let activation = activator.activate(request)?;
            let activated = self.state(fenced.switch_id, SwitchRole::Source, SwitchStage::Fenced, &detail);
            source.transfer.set_state(&activated).await?;
            self.log(LogLevel::Warning, activation.summary());
            Ok(activation)
        })
        .await
    }

    pub async fn roll_back(&self, source_only: bool) -> Result<SwitchStatus> {
        self.run("rollback", self.roll_back_now(source_only)).await
    }

    async fn roll_back_now(&self, source_only: bool) -> Result<SwitchStatus> {
        let transfer = &self.source()?.storage.transfer;
        let state = transfer.state().await?;
        let state = state.filter(|state| state.role == SwitchRole::Source && state.stage != SwitchStage::Active);
        let state = state.ok_or_else(|| {
            PortabilityError::refused("There is no switch in progress on the source; nothing to roll back.")
        })?;
        if state.stage == SwitchStage::Finalized {
            return Err(PortabilityError::refused(
                "The switch was finalized; the source is retired. To go back, run the same flow in reverse (new \
                 backend to old backend).",
            ));
        }

        let discarded = if source_only { None } else { self.discardable_target(state.switch_id).await? };
        if let Some(activator) = &self.services.activator
            && Detail::of(Some(&state)).is_activated
        {
            activator.restore(state.switch_id)?;
        }

        if let Some(target) = discarded {
            target.discard_imported(state.switch_id).await?;
            target.clear_state().await?;
            self.log(LogLevel::Warning, "the target's imported data was discarded");
        }

        let released = transfer.release_queue(state.switch_id).await?;
        let detail = Detail { note: Some("rolled back".to_owned()), ..Detail::default() };
        transfer.set_state(&self.state(state.switch_id, SwitchRole::Source, SwitchStage::Active, &detail)).await?;
        self.services.host.resume_accepting();
        self.services.host.resume_dispatch();
        self.log(
            LogLevel::Warning,
            &format!(
                "switch {} rolled back: {released} queued rows released, the source accepts and dispatches again",
                state.switch_id
            ),
        );
        self.status().await
    }

    async fn discardable_target(&self, switch_id: Uuid) -> Result<Option<&StorageTransfer>> {
        let Some(target) = &self.target else {
            return Err(PortabilityError::refused(
                "The target store is not configured, so its imported data cannot be discarded. Give the target \
                 settings, or roll back only the source (the target's data is then left for manual cleanup).",
            ));
        };
        let transfer = &target.storage.transfer;
        let Some(state) = transfer.state().await? else {
            return Ok(None);
        };
        if state.switch_id != switch_id {
            return Err(PortabilityError::refused(format!(
                "The target belongs to a different switch ({}); it is not touched.",
                state.switch_id
            )));
        }

        if state.stage == SwitchStage::Active {
            return Err(PortabilityError::refused(
                "The target is already active and may have delivered the imported mail, so the source cannot be \
                 un-fenced (that could send mail twice). Go back by running the same flow in reverse: the target is \
                 fenced and what is still queued is transferred back.",
            ));
        }

        Ok(Some(transfer))
    }

    pub async fn finalize(&self, deletes_bundle: bool, bundle: Option<&Path>) -> Result<SwitchStatus> {
        self.run("finalize", self.finalize_now(deletes_bundle, bundle)).await
    }

    async fn finalize_now(&self, deletes_bundle: bool, bundle: Option<&Path>) -> Result<SwitchStatus> {
        let source = &self.source()?.storage.transfer;
        let fenced = self.require_state(source, SwitchRole::Source, &[SwitchStage::Fenced]).await?;
        let target = self.target()?.storage.transfer.state().await?.ok_or_else(|| {
            PortabilityError::refused(
                "The target has no switch record; it was never imported into, or was rolled back.",
            )
        })?;
        if (target.switch_id, target.stage) != (fenced.switch_id, SwitchStage::Active) {
            return Err(PortabilityError::refused(format!(
                "The target is {} (switch {}); finalize is only allowed once the application runs on the new backend \
                 and the target is Active.",
                target.stage.name(),
                target.switch_id
            )));
        }

        let detail = Detail::of(Some(&fenced));
        let bundle = self.bundle_of_switch(bundle.or(detail.bundle.as_deref()), fenced.switch_id).await?;
        if let Some(bundle) = &bundle {
            self.require_whole_history(bundle, fenced.switch_id).await?;
        }

        let finalized = self.state(fenced.switch_id, SwitchRole::Source, SwitchStage::Finalized, &detail);
        source.set_state(&finalized).await?;
        if let Some(activator) = &self.services.activator {
            activator.forget(fenced.switch_id)?;
        }

        if let Some(bundle) = bundle.filter(|_| deletes_bundle) {
            let directory = bundle.root().to_path_buf();
            in_background(move || {
                std::fs::remove_dir_all(&directory).map_err(|error| unusable(&directory, error))
            })
            .await?;
        }

        self.log(
            LogLevel::Warning,
            &format!(
                "switch {} finalized; the old data is untouched and can now be removed by the owner",
                fenced.switch_id
            ),
        );
        self.status().await
    }

    async fn bundle_of_switch(&self, directory: Option<&Path>, switch_id: Uuid) -> Result<Option<BundleReader>> {
        let Some(directory) = directory else {
            return Ok(None);
        };
        if !BundleReader::exists_in(directory).await? {
            return Ok(None);
        }

        let bundle = BundleReader::open(directory).await?;
        Ok(Some(bundle).filter(|bundle| bundle.manifest().switch_id == switch_id))
    }

    async fn require_whole_history(&self, bundle: &BundleReader, switch_id: Uuid) -> Result<()> {
        let transfer = &self.target()?.storage.transfer;
        let manifest = bundle.manifest();
        if !manifest.history.is_included || !transfer.has_part(Part::History) {
            return Ok(());
        }

        let chunks = manifest.files.iter().filter(|file| file.kind == FileKind::Rows && file.is_history()).count();
        let applied = transfer.applied_chunks(switch_id, Part::History).await?.len();
        if manifest.history.is_complete && applied >= chunks {
            return Ok(());
        }

        let unfinished = if manifest.history.is_complete { "" } else { ", and the export is incomplete" };
        Err(PortabilityError::refused(format!(
            "History is not fully copied to the target yet ({applied} of {chunks} chunks applied{unfinished}). The \
             source is kept until that copy is verified."
        )))
    }

    pub async fn status(&self) -> Result<SwitchStatus> {
        let source = match &self.source {
            Some(source) => source.storage.transfer.state().await?,
            None => None,
        };
        let target = match &self.target {
            Some(target) => target.storage.transfer.state().await?,
            None => None,
        };
        let known = source.as_ref().or(target.as_ref());
        let detail = Detail::of(known);
        Ok(SwitchStatus {
            switch_id: known.map(|state| state.switch_id),
            source: source.as_ref().map(|state| state.stage),
            target: target.as_ref().map(|state| state.stage),
            mode: known.map(|_| detail.mode),
            is_activated: detail.is_activated,
            summary: summary_of(source.as_ref(), target.as_ref(), detail.is_activated),
            bundle: detail.bundle,
        })
    }
}

fn summary_of(source: Option<&SwitchState>, target: Option<&SwitchState>, is_activated: bool) -> String {
    use SwitchStage::{Active, Confirmed, Draining, Fenced, Finalized, Importing, Quiescing, Verified};
    let (source, target) = (source.map(|state| state.stage), target.map(|state| state.stage));
    let summary = match (source, target) {
        (None | Some(Active), None) => "No switch in progress.",
        (Some(Draining), _) => "Source draining: not accepting; waiting for the queue to empty.",
        (Some(Quiescing), _) => "Source finishing the deliveries in progress.",
        (Some(Fenced), None) => "Source fenced; export the bundle next.",
        (Some(Fenced), Some(Importing)) => "Target importing.",
        (Some(Fenced), Some(Verified)) => "Target verified; confirm next.",
        (Some(Fenced), Some(Confirmed)) if is_activated => {
            "Activated: restart the application on the new backend."
        }
        (Some(Fenced), Some(Confirmed)) => "Target confirmed; activate next.",
        (Some(Fenced), Some(Active)) => "Target active; finalize when satisfied.",
        (Some(Finalized), _) => "Finalized: the source is retired.",
        _ => {
            let name = |stage: Option<SwitchStage>| stage.map_or("none", SwitchStage::name);
            return format!("Source {}, target {}.", name(source), name(target));
        }
    };
    summary.to_owned()
}
