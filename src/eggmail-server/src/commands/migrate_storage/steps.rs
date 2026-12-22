use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use eggmail_storage::records::SwitchStage;
use eggmail_storage_portability::{
    Activation, BundleAccess, CheckStatus, ImportOptions, ImportScope, PreflightReport, Progress, Result,
    StartRequest, SwitchEngine, SwitchMode, SwitchStatus,
};
use tokio::time::sleep;

use super::arguments::{Arguments, Step};
use crate::commands::{Console, Exit};

const TIME_BETWEEN_DRAIN_CHECKS: Duration = Duration::from_millis(500);
const TIME_BETWEEN_PROGRESS_LINES: Duration = Duration::from_secs(1);

const STILL_DRAINING: &str = "The source is draining: it no longer accepts mail, but its delivery queue is not \
                              empty. Offline nothing delivers it: start the application (it keeps delivering and \
                              fences itself when the queue is empty), then run 'export' again; or roll back and use \
                              --quiesce.";

pub(super) struct StepRun<'r, 'w> {
    pub(super) arguments: &'r Arguments,
    pub(super) engine: &'r SwitchEngine,
    pub(super) passphrase: String,
    pub(super) quiesce_timeout: Duration,
    pub(super) console: &'r mut Console<'w>,
}

impl StepRun<'_, '_> {
    pub(super) async fn run(self) -> Result<Exit> {
        match self.arguments.step {
            Step::Preflight => self.preflight().await,
            Step::Export => self.export().await,
            Step::Import => self.import().await,
            Step::Verify => self.verify().await,
            Step::Confirm => {
                let status = self.engine.confirm().await?;
                Ok(self.finish("Confirmed", &status))
            }
            Step::Activate => self.activate().await,
            Step::Rollback => {
                let status = self.engine.roll_back(self.arguments.is_source_only).await?;
                Ok(self.finish("Rolled back", &status))
            }
            Step::Finalize => {
                let (deletes_bundle, bundle) = (self.arguments.deletes_bundle, self.arguments.bundle.as_deref());
                let status = self.engine.finalize(deletes_bundle, bundle).await?;
                Ok(self.finish("Finalized", &status))
            }
            Step::Status => self.status().await,
        }
    }

    fn finish(self, done: &str, status: &SwitchStatus) -> Exit {
        self.console.say(format_args!("{done}. {}", status.summary));
        Exit::Success
    }

    fn start_request(&self) -> StartRequest {
        StartRequest {
            switch_id: None,
            mode: self.arguments.mode,
            quiesce_timeout: self.arguments.quiesce_timeout.unwrap_or(self.quiesce_timeout),
            skips_history: self.arguments.skips_history,
            copies_history_after_activation: self.arguments.copies_history_after_activation,
            bundle: self.arguments.bundle.clone(),
            passphrase: Some(self.passphrase.clone()).filter(|passphrase| !passphrase.is_empty()),
            accepts_unprotected_target: self.arguments.accepts_unprotected_keys,
        }
    }

    fn bundle(&self) -> BundleAccess {
        BundleAccess { directory: self.bundle_directory(), passphrase: self.passphrase.clone() }
    }

    fn bundle_directory(&self) -> PathBuf {
        self.arguments.bundle.clone().unwrap_or_default()
    }

    async fn preflight(self) -> Result<Exit> {
        let report = self.engine.preflight(&self.start_request()).await?;
        self.console.say("Preflight:");
        self.console.say(describe_preflight(&report));
        if !report.can_proceed() {
            self.console.say("Preflight failed: fix the errors above.");
            return Ok(Exit::Refused);
        }

        self.console.say("Preflight passed.");
        Ok(Exit::Success)
    }

    async fn export(mut self) -> Result<Exit> {
        let status = self.engine.status().await?;
        let stage = match status.source {
            Some(stage @ (SwitchStage::Draining | SwitchStage::Quiescing | SwitchStage::Fenced)) => stage,
            _ => match self.start().await? {
                Ok(stage) => stage,
                Err(exit) => return Ok(exit),
            },
        };
        if self.arguments.is_dry_run {
            self.console.say(format_args!(
                "Dry run: a switch is already in progress (source {}); nothing was changed.",
                stage.name()
            ));
            return Ok(Exit::Success);
        }

        if stage == SwitchStage::Draining && !self.has_drained().await? {
            self.console.say(STILL_DRAINING);
            return Ok(Exit::NotReady);
        }

        let (bundle, skips_history) = (self.bundle(), self.arguments.skips_history);
        let lines = ProgressLines::on(self.console);
        let export = self.engine.export(&bundle, skips_history, &|progress| lines.show(progress)).await?;
        self.console.say(format_args!(
            "Exported {} rows ({} bytes) to {}; {} queued rows are marked transferred.",
            export.rows,
            export.bytes,
            export.bundle.display(),
            export.held_rows
        ));
        self.list_notes(&export.notes);
        self.console.say(
            "The source is fenced and untouched. Treat the bundle as sensitive; delete it after finalizing. Next: \
             'import' into the target.",
        );
        Ok(Exit::Success)
    }

    async fn start(&mut self) -> Result<Result<SwitchStage, Exit>> {
        let request = self.start_request();
        let report = self.engine.preflight(&request).await?;
        self.console.say("Preflight:");
        self.console.say(describe_preflight(&report));
        if !report.can_proceed() {
            self.console.say("Preflight failed: nothing was changed.");
            return Ok(Err(Exit::Refused));
        }

        if self.arguments.is_dry_run {
            let hand_over = match request.mode {
                SwitchMode::Drain => "drain",
                SwitchMode::Quiesce => "quiesce",
            };
            let directory = self.bundle_directory();
            let directory = std::path::absolute(&directory).unwrap_or(directory);
            self.console.say(format_args!(
                "Dry run: nothing was changed. A real run would {hand_over} the source, fence it and write the bundle \
                 to {}.",
                directory.display()
            ));
            return Ok(Err(Exit::Success));
        }

        let status = self.engine.start(&request, &|_| {}).await?;
        let stage = status.source.unwrap_or(SwitchStage::Active);
        let id = status.switch_id.unwrap_or_default();
        self.console.say(format_args!("Switch {id} started: source is {}.", stage.name()));
        Ok(Ok(stage))
    }

    async fn has_drained(&self) -> Result<bool> {
        let started = Instant::now();
        loop {
            if self.engine.advance().await?.source != Some(SwitchStage::Draining) {
                return Ok(true);
            }

            let left = self.arguments.wait.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Ok(false);
            }

            sleep(left.min(TIME_BETWEEN_DRAIN_CHECKS)).await;
        }
    }

    async fn import(mut self) -> Result<Exit> {
        let arguments = self.arguments;
        let scope = if arguments.is_history_only {
            ImportScope::HistoryOnly
        } else if arguments.skips_history || arguments.copies_history_after_activation {
            ImportScope::WithoutHistory
        } else {
            ImportScope::All
        };
        let options = ImportOptions { scope, accepts_unprotected_target: arguments.accepts_unprotected_keys };
        let bundle = self.bundle();
        let lines = ProgressLines::on(self.console);
        let import = self.engine.import(&bundle, options, &|progress| lines.show(progress)).await?;
        self.console.say(format_args!(
            "Imported {} rows in {} chunks ({} chunks were already applied). History chunks: {} of {}.",
            import.rows,
            import.chunks,
            import.chunks_already_applied,
            import.history_chunks,
            import.history_chunks_in_bundle
        ));
        self.list_notes(&import.notes);
        self.console.say("Next: 'verify'.");
        Ok(Exit::Success)
    }

    async fn verify(mut self) -> Result<Exit> {
        let bundle = self.bundle();
        let lines = ProgressLines::on(self.console);
        let report = self.engine.verify(&bundle, &|progress| lines.show(progress)).await?;
        self.console.say(format_args!(
            "Checked {} bundle files ({} bytes); {} queued rows are held until activation.",
            report.files_checked, report.bytes_checked, report.held_rows
        ));
        for table in &report.tables {
            let checksum = if table.is_checksum_equal { "ok" } else { "DIFFERS" };
            let secrets = match table.are_secrets_equal {
                Some(true) => "  secrets ok",
                Some(false) => "  secrets DIFFER",
                None => "",
            };
            self.console.say(format_args!(
                "  {:<24} {:>10} of {:>10} rows  checksum {checksum}{secrets}",
                table.table, table.actual_rows, table.expected_rows
            ));
        }

        self.list_notes(&report.notes);
        if !report.is_ok() {
            for problem in &report.problems {
                self.console.complain(format_args!("  PROBLEM: {problem}"));
            }

            return Ok(Exit::DamagedBundle);
        }

        self.console.say("Verified. Next: 'confirm', then 'activate'.");
        Ok(Exit::Success)
    }

    async fn activate(self) -> Result<Exit> {
        let activation = self.engine.activate().await?;
        self.console.say(activation.summary());
        if let Activation::CutoverPatch { patch, .. } = &activation {
            self.console.say(format_args!("\n{patch}"));
        }

        Ok(Exit::Success)
    }

    async fn status(self) -> Result<Exit> {
        let status = self.engine.status().await?;
        let stage_of = |stage: Option<SwitchStage>| stage.map_or("no switch", SwitchStage::name);
        let id = status.switch_id.map_or_else(|| "none".to_owned(), |id| id.to_string());
        self.console.say(format_args!("Switch: {id}"));
        self.console.say(format_args!("Source: {}", stage_of(status.source)));
        self.console.say(format_args!("Target: {}", stage_of(status.target)));
        self.console.say(&status.summary);
        Ok(Exit::Success)
    }

    fn list_notes(&mut self, notes: &[String]) {
        for note in notes {
            self.console.say(format_args!("  note: {note}"));
        }
    }
}

pub(super) fn describe_preflight(report: &PreflightReport) -> String {
    let mut text = String::new();
    for check in &report.checks {
        let status = match check.status {
            CheckStatus::Ok => "ok     ",
            CheckStatus::Warning => "warning",
            CheckStatus::Error => "ERROR  ",
        };
        let _ = writeln!(text, "  [{status}] {}: {}", check.name, check.message);
    }

    if !report.not_carried.is_empty() {
        let _ = writeln!(text, "  Will not carry over:");
        for what in &report.not_carried {
            let _ = writeln!(text, "    - {what}");
        }
    }

    text.truncate(text.trim_end().len());
    text
}

struct ProgressLines<'c> {
    state: Mutex<ProgressState<'c>>,
}

struct ProgressState<'c> {
    output: &'c mut (dyn Write + Send),
    last: Option<(&'static str, Instant)>,
}

impl<'c> ProgressLines<'c> {
    fn on(console: &'c mut Console<'_>) -> Self {
        Self { state: Mutex::new(ProgressState { output: &mut *console.output, last: None }) }
    }

    fn show(&self, progress: &Progress) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let is_recent = state.last.is_some_and(|(phase, at)| {
            phase == progress.phase && at.elapsed() < TIME_BETWEEN_PROGRESS_LINES
        });
        if is_recent && progress.done < progress.total {
            return;
        }

        state.last = Some((progress.phase, Instant::now()));
        let _ = writeln!(state.output, "  {}", progress.message);
    }
}
