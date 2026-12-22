pub mod collector;
pub mod model;
pub mod reader;
pub mod writer;
mod xml_writer;

pub use collector::{AggregateCollector, CollectorOptions, Observation, PendingReport};
pub use model::{
    AggregateReport, DkimReportResult, DkimReportStatus, PolicyOverride, PolicyOverrideReason, PublishedPolicy,
    ReportMetadata, ReportRecord, SpfReportResult,
};
pub use reader::InvalidReport;
pub use writer::ReportFile;
pub use xml_writer::XmlLayout;
