pub mod domain_names;
pub mod evaluator;
pub mod macros;
pub mod options;
pub mod record;
pub mod result;

pub use evaluator::SpfEvaluator;
pub use macros::{MacroContext, MacroKind, MacroString};
pub use options::{DEFAULT_EXPLANATION, SpfOptions};
pub use record::{Directive, Mechanism, PrefixLengths, SpfRecord, SpfSyntaxError, UnknownModifier, is_spf_record};
pub use result::{SpfIdentity, SpfRequest, SpfResult, SpfSessionResult, SpfStatus};
