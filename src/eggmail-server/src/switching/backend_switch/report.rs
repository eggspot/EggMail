use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::transfer::TransferTable;
use eggmail_storage::{Part, StorageBackend};
use eggmail_storage_portability::{Activation, Check, CheckStatus, PreflightReport, Progress, VerifyReport};
use time::OffsetDateTime;

use super::session::Phase;
use crate::api::operations::backend_name;
use crate::storage_switch::{
    CutoverPatch, Preflight, PreflightCheck, PreflightCounts, PreflightEstimate, SwitchDirection, SwitchProgress,
    SwitchStatus, Verification, VerifiedTable,
};

const QUEUE_TABLE: &str = "delivery_queue";

pub(super) fn other_backend(backend: StorageBackend) -> StorageBackend {
    match backend {
        StorageBackend::Sqlite => StorageBackend::Postgres,
        StorageBackend::Postgres => StorageBackend::Sqlite,
    }
}

pub(super) fn direction_of(from: StorageBackend, to: StorageBackend) -> SwitchDirection {
    SwitchDirection { from: backend_name(from), to: backend_name(to) }
}

pub(super) fn preflight_of(report: &PreflightReport, is_held_by_deployment: bool) -> Preflight {
    let rows_of = |part: Part| {
        TransferTable::of_part(part).filter_map(|table| report.source_rows.get(table.name())).sum::<u64>()
    };
    Preflight {
        ok: report.can_proceed(),
        checks: report.checks.iter().map(check_of).collect(),
        counts: PreflightCounts {
            queued_messages: report.source_rows.get(QUEUE_TABLE).copied().unwrap_or(0),
            history_rows: rows_of(Part::History),
            history_bytes: 0,
            stats_rows: rows_of(Part::Stats),
        },
        estimate: Some(PreflightEstimate { seconds: None, bytes: Some(report.estimated_bytes()), unverified: true }),
        not_carried: report.not_carried.clone(),
        orchestrator_managed: is_held_by_deployment,
    }
}

fn check_of(check: &Check) -> PreflightCheck {
    PreflightCheck {
        name: check.name.to_owned(),
        ok: check.status != CheckStatus::Error,
        message: check.message.clone(),
        severity: match check.status {
            CheckStatus::Ok => "info",
            CheckStatus::Warning => "warning",
            CheckStatus::Error => "error",
        },
    }
}

pub(super) fn progress_of(phase: Phase, progress: &Progress) -> SwitchProgress {
    let Progress { done, total, .. } = *progress;
    let percent = (done.saturating_mul(100)).checked_div(total).unwrap_or(0).min(100);
    let when_counted = |rows: u64| (total > 0).then_some(rows);
    SwitchProgress {
        phase: phase.name().to_owned(),
        percent: u8::try_from(percent).unwrap_or(100),
        rows_done: when_counted(done),
        rows_total: when_counted(total),
    }
}

pub(super) fn verification_of(report: &VerifyReport, checked_at: OffsetDateTime) -> Verification {
    let tables = report.tables.iter().map(|table| VerifiedTable {
        table: table.table.to_owned(),
        expected: table.expected_rows,
        actual: table.actual_rows,
    });
    let mut checked = report.tables.iter();
    Verification {
        ok: report.is_ok(),
        tables: tables.collect(),
        checksums_ok: checked.all(|table| table.is_checksum_equal && table.are_secrets_equal != Some(false)),
        checked_at: Some(timestamps::iso_milliseconds(checked_at)),
    }
}

pub(super) fn cutover_of(activation: &Activation) -> CutoverPatch {
    match activation {
        Activation::CutoverPatch { patch, .. } => CutoverPatch { kind: "patch", text: patch.clone() },
        Activation::BootstrapFileWritten { summary, .. } => CutoverPatch { kind: "bootstrap", text: summary.clone() },
    }
}

pub(super) fn status_of_record(state: &SwitchState, current: StorageBackend) -> SwitchStatus {
    let other = other_backend(current);
    let direction = match state.role {
        SwitchRole::Source => direction_of(current, other),
        SwitchRole::Target => direction_of(other, current),
    };
    SwitchStatus {
        switch_id: Some(ids::compact(state.switch_id)),
        direction: Some(direction),
        updated_at: Some(timestamps::iso_milliseconds(state.updated_at)),
        ..SwitchStatus::in_state(stage_name(state.role, state.stage))
    }
}

fn stage_name(role: SwitchRole, stage: SwitchStage) -> &'static str {
    match (role, stage) {
        (SwitchRole::Source, SwitchStage::Draining) => "draining",
        (SwitchRole::Source, SwitchStage::Quiescing) => "quiescing",
        (SwitchRole::Source, SwitchStage::Fenced) => "fenced",
        (SwitchRole::Source, SwitchStage::Finalized) => "finalized",
        (SwitchRole::Target, SwitchStage::Importing) => "importing",
        (SwitchRole::Target, SwitchStage::Verified) => "verified",
        (SwitchRole::Target, SwitchStage::Confirmed) => "confirmed",
        (SwitchRole::Target, SwitchStage::Active) => "active",
        _ => "none",
    }
}
