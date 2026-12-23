use eggmail_auth::reports::{AggregateReport, XmlLayout};

pub(crate) fn run(input: &[u8]) {
    if let Ok(report) = AggregateReport::read(input) {
        let written = report.to_xml(XmlLayout::Compact);
        assert!(AggregateReport::read(written.as_bytes()).is_ok(), "a report does not read back: {written}");
    }
}
