mod cache;
mod fetcher;
mod policies;
mod policy;
mod record;

pub use fetcher::{MtaStsFetchError, MtaStsFetchFailure, MtaStsFetcher};
pub use policies::{MtaStsLookup, MtaStsOptions, MtaStsPolicies, MtaStsSource};
pub use policy::{
    InvalidMtaStsPolicy, MAX_AGE, MAX_MX_PATTERNS, MAX_POLICY_BYTES, MtaStsMode, MtaStsPolicy, MxPattern,
};
pub use record::{parse_id, select_id};
