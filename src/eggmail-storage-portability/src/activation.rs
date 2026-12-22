use std::path::PathBuf;

use eggmail_storage::StorageOptions;
use uuid::Uuid;

use crate::error::Result;

#[derive(Debug, Clone, Copy)]
pub struct ActivationRequest<'a> {
    pub switch_id: Uuid,
    pub source: &'a StorageOptions,
    pub target: &'a StorageOptions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activation {
    BootstrapFileWritten { file: PathBuf, summary: String },
    CutoverPatch { patch: String, summary: String },
}

impl Activation {
    pub fn summary(&self) -> &str {
        match self {
            Self::BootstrapFileWritten { summary, .. } | Self::CutoverPatch { summary, .. } => summary,
        }
    }

    pub fn patch(&self) -> Option<&str> {
        match self {
            Self::BootstrapFileWritten { .. } => None,
            Self::CutoverPatch { patch, .. } => Some(patch),
        }
    }
}

pub trait SwitchActivator: Send + Sync {
    fn activate(&self, request: ActivationRequest<'_>) -> Result<Activation>;

    fn restore(&self, switch_id: Uuid) -> Result<()>;

    fn forget(&self, switch_id: Uuid) -> Result<()>;
}
