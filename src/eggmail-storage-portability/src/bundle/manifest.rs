use std::collections::BTreeMap;

use eggmail_core::hex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::checksum::{HashSum, TableChecksum};
use crate::error::{PortabilityError, Result};
use crate::requests::SwitchMode;

pub const FORMAT_VERSION: &str = "2.0.0";
pub const MANIFEST_NAME: &str = "manifest.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub format_version: String,
    pub switch_id: Uuid,
    pub mode: SwitchMode,
    pub created_at: String,
    pub created_by: String,
    pub source: BundleSource,
    pub effective_settings: BTreeMap<String, String>,
    pub secrets: BundleSecrets,
    pub history: BundleHistory,
    pub tables: Vec<BundleTable>,
    pub files: Vec<BundleFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleSource {
    pub backend: String,
    pub history_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleSecrets {
    pub scheme: String,
    pub iterations: u32,
    pub salt: String,
    pub digest_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleHistory {
    pub is_included: bool,
    pub is_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_day: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleTable {
    pub name: String,
    pub part: String,
    pub rows: u64,
    pub held_rows: u64,
    pub checksum: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    Rows,
    Bodies,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleFile {
    pub path: String,
    pub kind: FileKind,
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
    pub rows: u64,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionOnly {
    format_version: String,
}

impl Manifest {
    pub fn of_json(json: &[u8]) -> Result<Self> {
        let invalid =
            |error: serde_json::Error| PortabilityError::damaged(format!("{MANIFEST_NAME} is not valid: {error}"));
        let VersionOnly { format_version } = serde_json::from_slice(json).map_err(invalid)?;
        check_format_version(&format_version)?;
        serde_json::from_slice(json).map_err(invalid)
    }

    pub fn to_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(self)
            .map_err(|error| PortabilityError::failed("The manifest cannot be written.").caused_by(error))
    }

    pub fn file(&self, path: &str) -> Option<&BundleFile> {
        self.files.iter().find(|file| file.path == path)
    }

    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }

    pub fn rows(&self) -> u64 {
        self.tables.iter().map(|table| table.rows).sum()
    }

    pub fn put_table(&mut self, table: BundleTable) {
        match self.tables.iter_mut().find(|known| known.name == table.name) {
            Some(known) => *known = table,
            None => self.tables.push(table),
        }
    }
}

impl BundleTable {
    pub fn of(name: &str, part: &str, checksum: &TableChecksum) -> Self {
        Self {
            name: name.to_owned(),
            part: part.to_owned(),
            rows: checksum.rows,
            held_rows: checksum.held_rows,
            checksum: checksum.sum.to_hex(),
            secret_digest: checksum.secrets.map(HashSum::to_hex),
        }
    }

    pub fn checksum(&self) -> Result<TableChecksum> {
        let sum = |text: &str| {
            HashSum::of_hex(text).ok_or_else(|| {
                PortabilityError::damaged(format!("{MANIFEST_NAME}: {} has a checksum that is not one.", self.name))
            })
        };
        Ok(TableChecksum {
            rows: self.rows,
            held_rows: self.held_rows,
            sum: sum(&self.checksum)?,
            secrets: self.secret_digest.as_deref().map(sum).transpose()?,
        })
    }
}

impl BundleFile {
    pub fn is_history(&self) -> bool {
        self.path.starts_with(super::HISTORY_PREFIX)
    }

    pub(super) fn has_hash(&self, hash: &[u8]) -> bool {
        self.sha256.eq_ignore_ascii_case(&hex::encode(hash))
    }
}

pub fn check_format_version(version: &str) -> Result<()> {
    let numbers: Option<Vec<u32>> = version.split('.').map(|number| number.parse().ok()).collect();
    let Some(&[major, _, _]) = numbers.as_deref() else {
        return Err(PortabilityError::damaged(format!("'{version}' is not a valid bundle format version.")));
    };
    match major {
        2 => Ok(()),
        0 | 1 => Err(PortabilityError::damaged(format!(
            "Bundle format {version} is no longer supported by this EggMail ({FORMAT_VERSION})."
        ))),
        _ => Err(PortabilityError::damaged(format!(
            "Bundle format {version} is newer than this EggMail understands ({FORMAT_VERSION}); upgrade EggMail first."
        ))),
    }
}
