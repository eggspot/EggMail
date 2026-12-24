mod chain;
pub mod headers;
pub mod result;
pub mod sealer;
pub mod validator;

pub use headers::{ArcHeaderKind, ArcMessageSignature, ArcResults, ArcSeal, InvalidArcHeader, SigningTags};
pub use result::{ArcChainResult, ArcChainStatus, ArcFailure};
pub use sealer::{ArcSealError, ArcSealer, ArcSealerOptions, NotSealedReason, SealOutcome};
pub use validator::{ArcValidator, ArcValidatorOptions};

pub const MAX_INSTANCE: usize = 50;
pub const MAX_HEADER_LENGTH: usize = 16 * 1024;
const ALGORITHM: &str = "rsa-sha256";
