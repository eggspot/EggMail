pub mod body_pack;
mod manifest;
mod reader;
mod secrets;
mod writer;

pub use manifest::{
    BundleFile, BundleHistory, BundleSecrets, BundleSource, BundleTable, FORMAT_VERSION, FileKind, MANIFEST_NAME,
    Manifest, check_format_version,
};
pub use reader::{BundleCheck, BundleReader};
pub use secrets::{BundleKeys, SHORTEST_PASSPHRASE};
pub(crate) use secrets::{check_passphrase, short_passphrase};
pub use writer::{BundleWriter, NewFile};

pub const HISTORY_PREFIX: &str = "history/";
