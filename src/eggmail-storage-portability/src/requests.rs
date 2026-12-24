use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use eggmail_storage::records::SwitchStage;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type Observer<'a> = &'a (dyn Fn(&Progress) + Send + Sync);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SwitchMode {
    #[default]
    Drain,
    Quiesce,
}

impl SwitchMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Drain => "drain",
            Self::Quiesce => "quiesce",
        }
    }

    pub fn of_name(name: &str) -> Option<Self> {
        [Self::Drain, Self::Quiesce].into_iter().find(|mode| mode.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkLimits {
    pub rows: u64,
    pub bytes: usize,
}

impl Default for ChunkLimits {
    fn default() -> Self {
        Self { rows: 5000, bytes: 32 * 1024 * 1024 }
    }
}

#[derive(Clone)]
pub struct StartRequest {
    pub switch_id: Option<Uuid>,
    pub mode: SwitchMode,
    pub quiesce_timeout: Duration,
    pub skips_history: bool,
    pub copies_history_after_activation: bool,
    pub bundle: Option<PathBuf>,
    pub passphrase: Option<String>,
    pub accepts_unprotected_target: bool,
}

impl Default for StartRequest {
    fn default() -> Self {
        Self {
            switch_id: None,
            mode: SwitchMode::Drain,
            quiesce_timeout: Duration::from_secs(30),
            skips_history: false,
            copies_history_after_activation: false,
            bundle: None,
            passphrase: None,
            accepts_unprotected_target: false,
        }
    }
}

#[derive(Clone)]
pub struct BundleAccess {
    pub directory: PathBuf,
    pub passphrase: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportScope {
    #[default]
    All,
    WithoutHistory,
    HistoryOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportOptions {
    pub scope: ImportScope,
    pub accepts_unprotected_target: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub status: CheckStatus,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PreflightReport {
    pub checks: Vec<Check>,
    pub source_rows: BTreeMap<&'static str, u64>,
    pub spool_bytes: u64,
    pub not_carried: Vec<String>,
}

impl PreflightReport {
    pub fn can_proceed(&self) -> bool {
        self.errors().next().is_none()
    }

    pub fn errors(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|check| check.status == CheckStatus::Error)
    }

    pub fn estimated_bytes(&self) -> u64 {
        const ESTIMATED_BYTES_PER_ROW: u64 = 400;
        self.source_rows.values().sum::<u64>() * ESTIMATED_BYTES_PER_ROW + self.spool_bytes
    }

    pub(crate) fn add(&mut self, name: &'static str, status: CheckStatus, message: impl Into<String>) {
        self.checks.push(Check { name, status, message: message.into() });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub phase: &'static str,
    pub table: Option<&'static str>,
    pub done: u64,
    pub total: u64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
    pub switch_id: Uuid,
    pub bundle: PathBuf,
    pub rows: u64,
    pub bytes: u64,
    pub held_rows: u64,
    pub is_history_complete: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportSummary {
    pub switch_id: Uuid,
    pub rows: u64,
    pub chunks: u64,
    pub chunks_already_applied: u64,
    pub history_chunks: u64,
    pub history_chunks_in_bundle: u64,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableVerification {
    pub table: &'static str,
    pub expected_rows: u64,
    pub actual_rows: u64,
    pub is_checksum_equal: bool,
    pub are_secrets_equal: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VerifyReport {
    pub tables: Vec<TableVerification>,
    pub problems: Vec<String>,
    pub files_checked: u64,
    pub bytes_checked: u64,
    pub held_rows: u64,
    pub history_chunks: u64,
    pub history_chunks_in_bundle: u64,
    pub notes: Vec<String>,
}

impl VerifyReport {
    pub fn is_ok(&self) -> bool {
        self.problems.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchStatus {
    pub switch_id: Option<Uuid>,
    pub source: Option<SwitchStage>,
    pub target: Option<SwitchStage>,
    pub mode: Option<SwitchMode>,
    pub bundle: Option<PathBuf>,
    pub is_activated: bool,
    pub summary: String,
}
