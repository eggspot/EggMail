use eggmail_core::BoxFuture;
use serde::Serialize;

use crate::error::ServerError;

pub type SwitchResult<T> = Result<T, SwitchError>;

#[derive(Debug)]
pub enum SwitchError {
    NotReady(String),
    WrongState(String),
    Invalid { field: Option<&'static str>, problem: String },
    Failed(ServerError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchMode {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchTarget {
    PostgresConnection { name: String },
    Postgres { host: String, port: Option<u16>, database: String },
    Sqlite { directory: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchRequest {
    pub target: SwitchTarget,
    pub mode: SwitchMode,
    pub includes_queue: bool,
    pub includes_history: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preflight {
    pub ok: bool,
    pub checks: Vec<PreflightCheck>,
    pub counts: PreflightCounts,
    pub estimate: Option<PreflightEstimate>,
    pub not_carried: Vec<String>,
    pub orchestrator_managed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreflightCheck {
    pub name: String,
    pub ok: bool,
    pub message: String,
    pub severity: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightCounts {
    pub queued_messages: u64,
    pub history_rows: u64,
    pub history_bytes: u64,
    pub stats_rows: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PreflightEstimate {
    pub seconds: Option<u64>,
    pub bytes: Option<u64>,
    pub unverified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SwitchDirection {
    pub from: &'static str,
    pub to: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchProgress {
    pub phase: String,
    pub percent: u8,
    pub rows_done: Option<u64>,
    pub rows_total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifiedTable {
    pub table: String,
    pub expected: u64,
    pub actual: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub ok: bool,
    pub tables: Vec<VerifiedTable>,
    pub checksums_ok: bool,
    pub checked_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CutoverPatch {
    pub kind: &'static str,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchStatus {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub switch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<SwitchDirection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include: Option<Vec<&'static str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<SwitchProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_report: Option<Verification>,
    pub cutover_patch: Option<CutoverPatch>,
    pub orchestrator_managed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    pub error: Option<String>,
    pub available: bool,
}

impl SwitchStatus {
    pub fn in_state(state: impl Into<String>) -> Self {
        Self {
            state: state.into(),
            switch_id: None,
            direction: None,
            mode: None,
            include: None,
            progress: None,
            verify_report: None,
            cutover_patch: None,
            orchestrator_managed: false,
            started_at: None,
            updated_at: None,
            error: None,
            available: true,
        }
    }
}

pub trait StorageSwitch: Send + Sync {
    fn preflight(&self, request: SwitchRequest) -> BoxFuture<'_, SwitchResult<Preflight>>;

    fn start(&self, request: SwitchRequest, export_passphrase: String) -> BoxFuture<'_, SwitchResult<SwitchStatus>>;

    fn status(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>>;

    fn confirm(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>>;

    fn activate(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>>;

    fn roll_back(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>>;

    fn finalize(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>>;
}
