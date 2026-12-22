mod collector;
mod record;
mod report;
mod sender;
mod totals;

pub use collector::TlsReportCollector;
pub use record::{MAX_ENDPOINTS, ReportEndpoint, find_endpoints, parse_endpoint, parse_endpoints, select_endpoints};
pub use report::{GZIP_MEDIA_TYPE, TlsReport, TlsReporter};
pub use sender::{HttpsReportSender, ReportSendError};
pub use totals::{DomainTotals, FailedSession, FailureDetail, PolicyTotals, ReportLimits, ReportedPolicy};

pub(crate) fn tag_list(record: &str) -> impl Iterator<Item = Option<(&str, &str)>> {
    let blank = [' ', '\t'];
    record.split(';').map(move |field| field.trim_matches(blank)).filter(|field| !field.is_empty()).map(
        move |field| {
            let (name, value) = field.split_once('=')?;
            let name = name.trim_end_matches(blank);
            (!name.is_empty()).then(|| (name, value.trim_start_matches(blank)))
        },
    )
}
