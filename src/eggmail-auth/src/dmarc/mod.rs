pub mod evaluator;
pub mod record;
pub mod report_authorizer;
pub mod report_uri;

pub use evaluator::{
    AlignmentResult, DiscoveredPolicy, DkimOutcome, DmarcEvaluation, DmarcEvaluator, DmarcInput, DmarcStatus,
    PercentageDraw, PolicyLookup, SpfOutcome, is_aligned,
};
pub use record::{AlignmentMode, DmarcPolicy, DmarcRecord, InvalidDmarcRecord, is_dmarc_record};
pub use report_authorizer::{ReportAuthorization, ReportAuthorizer};
pub use report_uri::ReportUri;
