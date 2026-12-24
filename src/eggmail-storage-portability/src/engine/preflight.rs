use std::path::Path;

use eggmail_storage::options::SqliteSyncMode;
use eggmail_storage::records::{SwitchRole, SwitchStage};
use eggmail_storage::transfer::TransferTable;
use eggmail_storage::{Part, StorageBackend};

use super::{SwitchEndpoint, SwitchEngine, unsigned};
use crate::bundle::{BundleReader, SHORTEST_PASSPHRASE, short_passphrase};
use crate::effective_settings::{self, HISTORY_MODE};
use crate::error::Result;
use crate::files::{free_space, full_path, in_background, is_empty_or_missing};
use crate::requests::{CheckStatus, PreflightReport, StartRequest, SwitchMode};

const MOST_TABLES_NAMED: usize = 8;

impl SwitchEngine {
    pub async fn preflight(&self, request: &StartRequest) -> Result<PreflightReport> {
        let mut report = PreflightReport::default();
        let Some(source) = &self.source else {
            report.add("source", CheckStatus::Error, "The source store is not configured.");
            return Ok(report);
        };

        check_source(source, request, &mut report).await?;
        match &self.target {
            Some(target) => check_target(source, target, request, &mut report).await?,
            None => report.add(
                "target",
                CheckStatus::Warning,
                "No target store is configured; the target checks were skipped (export-only run).",
            ),
        }

        check_history(source, self.target.as_ref(), request, &mut report);
        report.not_carried.push(
            "The key ring of the source (the target keeps its own; secrets are protected again), leases, ACME orders \
             in progress and their challenges (the target starts a pending order again), and the settings of the \
             deployment (ports, connection strings, Storage:Backend, sync modes, the key-protection certificate)."
                .to_owned(),
        );
        if let Some(bundle) = &request.bundle {
            check_bundle_location(bundle, &mut report).await?;
        }

        if let Some(passphrase) = &request.passphrase
            && passphrase.chars().count() < SHORTEST_PASSPHRASE
        {
            report.add("passphrase", CheckStatus::Error, short_passphrase());
        }

        Ok(report)
    }
}

async fn check_source(source: &SwitchEndpoint, request: &StartRequest, report: &mut PreflightReport) -> Result<()> {
    let (storage, transfer) = (&source.storage, &source.storage.transfer);
    let history = storage.options().history.mode.name();
    report.add("source", CheckStatus::Ok, format!("Source is {}, history {history}.", source.describe()));
    match transfer.state().await?.filter(|state| state.stage != SwitchStage::Active) {
        None => report.add("source-state", CheckStatus::Ok, "The source is active and not part of another switch."),
        Some(state) if state.role == SwitchRole::Source => report.add(
            "source-state",
            CheckStatus::Error,
            format!(
                "The source is already {} for switch {}; continue that switch or roll it back first.",
                state.stage.name(),
                state.switch_id
            ),
        ),
        Some(state) => report.add(
            "source-state",
            CheckStatus::Error,
            format!(
                "The source store is itself the target of switch {} ({}); finish or roll back that switch first.",
                state.switch_id,
                state.stage.name()
            ),
        ),
    }

    for table in TransferTable::all().iter().filter(|table| transfer.has_part(table.part())) {
        report.source_rows.insert(table.name(), unsigned(transfer.count(table, None).await?));
    }

    let queue = storage.queue.statistics().await?;
    let queued = queue.queued + queue.leased + queue.deferred;
    report.spool_bytes = unsigned(queue.spool_bytes);
    let queue = match request.mode {
        SwitchMode::Drain => format!(
            "Drain: {queued} queued deliveries must be delivered or expire before the switch continues; nothing queued \
             moves."
        ),
        SwitchMode::Quiesce => format!(
            "Quiesce: {queued} queued deliveries ({} bytes of spooled messages) are transferred with their retry \
             state; deliveries in progress get {} s to finish.",
            report.spool_bytes,
            request.quiesce_timeout.as_secs()
        ),
    };
    report.add("queue", CheckStatus::Ok, queue);
    let size = format!(
        "{} rows in total ({} of them history); {} bytes of queued raw messages. The time depends on the disks and the \
         target; no throughput is assumed.",
        report.source_rows.values().sum::<u64>(),
        history_rows(report),
        report.spool_bytes
    );
    report.add("size", CheckStatus::Ok, size);
    Ok(())
}

async fn check_target(
    source: &SwitchEndpoint,
    target: &SwitchEndpoint,
    request: &StartRequest,
    report: &mut PreflightReport,
) -> Result<()> {
    let (from, to) = (source.storage.options(), target.storage.options());
    report.add(
        "target",
        CheckStatus::Ok,
        format!(
            "Target is {}, history {}; it is reachable and its schema is current.",
            target.describe(),
            to.history.mode.name()
        ),
    );
    if (from.backend, to.backend) == (StorageBackend::Sqlite, StorageBackend::Sqlite)
        && full_path(&from.sqlite.data_directory)? == full_path(&to.sqlite.data_directory)?
    {
        let problem = "Source and target are the same SQLite data directory.";
        report.add("target-distinct", CheckStatus::Error, problem);
    }

    check_target_is_empty(target, report).await?;
    let (status, protection) = match (target.keys_protected_at_rest, request.accepts_unprotected_target) {
        (true, _) => (CheckStatus::Ok, "The target's key protection is available."),
        (false, true) => (
            CheckStatus::Warning,
            "The target runs with Secrets:KeyProtection=None: the secrets are only as safe as its database \
             (acknowledged).",
        ),
        (false, false) => (
            CheckStatus::Error,
            "The target runs with Secrets:KeyProtection=None: the secrets would be only as safe as its database. \
             Configure a certificate, or acknowledge this explicitly (--accept-unprotected-keys).",
        ),
    };
    report.add("key-protection", status, protection);
    if to.backend == StorageBackend::Sqlite && to.sqlite.sync_mode == SqliteSyncMode::Off {
        report.add(
            "sync-mode",
            CheckStatus::Warning,
            "The target is SQLite with Sqlite:SyncMode=Off: it survives a crash of the process but not a loss of \
             power; a crash of the operating system can corrupt queue.db. Use Normal or Full if you need that safety.",
        );
    }

    let differences: Vec<String> = effective_settings::differences(from, to)
        .into_iter()
        .filter(|difference| difference.key != HISTORY_MODE)
        .map(|difference| format!("{} {} to {}", difference.key, difference.from, difference.to))
        .collect();
    if !differences.is_empty() {
        let differences = differences.join("; ");
        report.add(
            "effective-settings",
            CheckStatus::Warning,
            format!(
                "Effective settings differ between source and target: {differences}. The activation carries the \
                 source's values so behavior does not change."
            ),
        );
    }

    Ok(())
}

async fn check_target_is_empty(target: &SwitchEndpoint, report: &mut PreflightReport) -> Result<()> {
    let transfer = &target.storage.transfer;
    if let Some(state) = transfer.state().await? {
        report.add(
            "target-state",
            CheckStatus::Error,
            format!(
                "The target already has a switch record ({} {}, switch {}); roll that switch back or use an empty \
                 target.",
                state.role.name(),
                state.stage.name(),
                state.switch_id
            ),
        );
        return Ok(());
    }

    let tables = transfer.non_empty_tables().await?;
    if tables.is_empty() {
        report.add("target-empty", CheckStatus::Ok, "The target is empty.");
        return Ok(());
    }

    let problem =
        format!("The target is not empty ({}); the import refuses to merge into existing data.", some_of(&tables));
    report.add("target-empty", CheckStatus::Error, problem);
    Ok(())
}

fn check_history(
    source: &SwitchEndpoint,
    target: Option<&SwitchEndpoint>,
    request: &StartRequest,
    report: &mut PreflightReport,
) {
    let rows = history_rows(report);
    let (status, message) = if !source.storage.transfer.has_part(Part::History) {
        (
            CheckStatus::Ok,
            "The source records no per-message history (History:Mode=StatsOnly): there is none to move.".to_owned(),
        )
    } else if request.skips_history {
        report.not_carried.push(
            "Per-message history (events, content, retained raw messages) because it is skipped; it stays in the \
             read-only source."
                .to_owned(),
        );
        (CheckStatus::Warning, "History is skipped; it stays in the read-only source.".to_owned())
    } else if target.is_some_and(|target| !target.storage.transfer.has_part(Part::History)) {
        report.not_carried.push(
            "Per-message history, because the target runs History:Mode=StatsOnly; it stays in the read-only source."
                .to_owned(),
        );
        let message = "The target is StatsOnly: history is not carried to it and stays in the read-only source.";
        (CheckStatus::Warning, message.to_owned())
    } else if request.copies_history_after_activation {
        let message = format!(
            "History ({rows} rows) is copied after activation from the read-only source; the source is kept until \
             that copy is verified."
        );
        (CheckStatus::Ok, message)
    } else {
        (CheckStatus::Ok, format!("History ({rows} rows) is copied before activation, day by day (resumable)."))
    };
    report.add("history", status, message);
}

async fn check_bundle_location(bundle: &Path, report: &mut PreflightReport) -> Result<()> {
    let directory = full_path(bundle)?;
    if BundleReader::exists_in(&directory).await? {
        let message = format!(
            "'{}' already holds a bundle; an export continues it only if it belongs to the same switch.",
            directory.display()
        );
        report.add("bundle", CheckStatus::Warning, message);
    } else {
        let folder = directory.clone();
        if !in_background(move || is_empty_or_missing(&folder)).await? {
            let problem = format!("The bundle directory '{}' is not empty.", directory.display());
            report.add("bundle", CheckStatus::Error, problem);
            return Ok(());
        }
    }

    let estimate = report.estimated_bytes();
    let (status, message) = match in_background(move || Ok(free_space(&directory))).await? {
        Ok(free) if free / 2 < estimate => (
            CheckStatus::Warning,
            format!(
                "Free space {free} bytes may be tight for a bundle of roughly {estimate} bytes (estimate, unverified)."
            ),
        ),
        Ok(free) => (
            CheckStatus::Ok,
            format!("Free space {free} bytes; the bundle is roughly {estimate} bytes (estimate, unverified)."),
        ),
        Err(_) => (CheckStatus::Warning, "Free disk space could not be determined.".to_owned()),
    };
    report.add("disk-space", status, message);
    Ok(())
}

pub(super) fn some_of(tables: &[&str]) -> String {
    let named = tables[..tables.len().min(MOST_TABLES_NAMED)].join(", ");
    if tables.len() > MOST_TABLES_NAMED { format!("{named}, …") } else { named }
}

fn history_rows(report: &PreflightReport) -> u64 {
    TransferTable::of_part(Part::History).filter_map(|table| report.source_rows.get(table.name())).sum()
}
