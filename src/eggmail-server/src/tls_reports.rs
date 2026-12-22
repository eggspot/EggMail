mod journal;
mod sender;

pub use journal::{COMPLETION_GRACE, MAX_REPORT_AGE_DAYS, PendingReport, TlsReportJournal};
pub use sender::{LEASE_NAME, MAX_ATTEMPTS, TlsReportSender, TlsReportServices};

const LOG_SOURCE: &str = "tlsrpt";
