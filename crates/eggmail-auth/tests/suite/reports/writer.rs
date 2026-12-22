use std::collections::HashSet;
use std::io::Read as _;

use eggmail_auth::reports::{
    AggregateReport, DkimReportResult, DkimReportStatus, PolicyOverride, PolicyOverrideReason, ReportRecord,
    SpfReportResult, XmlLayout,
};
use eggmail_auth::spf::{SpfIdentity, SpfStatus};
use flate2::read::GzDecoder;

use crate::reports::schema::{Element, assert_follows_schema};
use crate::reports::support::{message_count, sample_record, sample_report};

fn report_of(record: ReportRecord) -> AggregateReport {
    AggregateReport { records: vec![record], ..sample_report(0) }
}

fn compact(report: &AggregateReport) -> String {
    report.to_xml(XmlLayout::Compact)
}

#[test]
fn both_layouts_follow_the_rfc_schema() {
    let mut report = sample_report(5);
    report.metadata.errors = vec!["first problem".to_owned(), "second problem".to_owned()];

    let (indented, compact) = (report.to_xml(XmlLayout::Indented), compact(&report));

    assert_follows_schema(&indented);
    assert_follows_schema(&compact);
    assert!(indented.contains("\n  <report_metadata>\n    <org_name>"), "{indented}");
    assert!(!compact.contains('\n'));
    assert!(compact.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?><feedback>"));
}

#[test]
fn values_are_written_as_the_schema_expects() {
    let expected = [
        ("version", "1.0"),
        ("report_metadata/org_name", "Receiver Inc"),
        ("report_metadata/date_range/begin", "1700000000"),
        ("report_metadata/date_range/end", "1700086399"),
        ("policy_published/domain", "example.com"),
        ("policy_published/adkim", "r"),
        ("policy_published/aspf", "s"),
        ("policy_published/p", "reject"),
        ("policy_published/sp", "quarantine"),
        ("policy_published/pct", "80"),
        ("policy_published/fo", "1"),
        ("record/row/source_ip", "192.0.2.1"),
        ("record/row/count", "1"),
        ("record/row/policy_evaluated/disposition", "none"),
        ("record/row/policy_evaluated/dkim", "pass"),
        ("record/row/policy_evaluated/spf", "fail"),
        ("record/identifiers/envelope_to", "recipient.example"),
        ("record/auth_results/spf/result", "softfail"),
        ("record/auth_results/spf/scope", "mfrom"),
    ];
    let root = Element::read(&compact(&sample_report(1)));
    for (path, value) in expected {
        assert_eq!(root.text_at(path), value, "{path}");
    }
}

#[test]
fn hostile_text_is_escaped_and_illegal_characters_are_replaced() {
    let mut record = sample_record(0);
    record.header_from = "exa<mple>&.com".to_owned();
    record.envelope_from = "a\u{1}b\u{FFFE}c.example".to_owned();
    record.envelope_to = Some("xn--ls8h.example😀".to_owned());
    record.dkim_results = vec![DkimReportResult {
        domain: "]]></feedback>".to_owned(),
        selector: Some("sel\0".to_owned()),
        status: DkimReportStatus::Pass,
        human_result: Some("line1\r\nline2".to_owned()),
    }];
    let report = report_of(record);

    let xml = compact(&report);

    let root = Element::read(&xml);
    assert_follows_schema(&xml);
    assert_eq!(root.text_at("record/identifiers/header_from"), "exa<mple>&.com");
    assert_eq!(root.text_at("record/identifiers/envelope_from"), "a?b?c.example");
    assert_eq!(root.text_at("record/identifiers/envelope_to"), "xn--ls8h.example😀");
    assert_eq!(root.text_at("record/auth_results/dkim/domain"), "]]></feedback>");
    assert_eq!(root.text_at("record/auth_results/dkim/human_result"), "line1\r\nline2");
}

#[test]
fn a_record_without_an_spf_result_still_has_one_in_the_report() {
    let xml = compact(&report_of(ReportRecord { spf_results: Vec::new(), ..sample_record(0) }));

    let root = Element::read(&xml);
    assert_follows_schema(&xml);
    assert_eq!(root.text_at("record/auth_results/spf/domain"), "bounce.example.com");
    assert_eq!(root.text_at("record/auth_results/spf/result"), "none");
}

#[test]
fn every_keyword_belongs_to_the_schema() {
    let mut record = sample_record(0);
    record.override_reasons =
        PolicyOverride::ALL.map(|kind| PolicyOverrideReason { kind, comment: None }).to_vec();
    record.dkim_results = DkimReportStatus::ALL
        .map(|status| DkimReportResult { status, ..record.dkim_results[0].clone() })
        .to_vec();
    record.spf_results = SpfStatus::ALL
        .map(|status| SpfReportResult { domain: "example.com".to_owned(), identity: SpfIdentity::Helo, status })
        .to_vec();
    let report = report_of(record);

    let xml = compact(&report);

    assert_follows_schema(&xml);
    assert_eq!(AggregateReport::read(xml.as_bytes()), Ok(report));
}

#[test]
fn the_compressed_report_holds_the_compact_document() {
    let report = sample_report(3);

    let mut xml = String::new();
    let compressed = report.to_gzip().expect("a compressed report");
    GzDecoder::new(compressed.as_slice()).read_to_string(&mut xml).expect("the document");

    assert_eq!(xml, compact(&report));
}

#[test]
fn file_names_follow_the_rfc_convention_without_unsafe_characters() {
    let mut report = sample_report(1);
    assert_eq!(report.file_name(), "receiver.example!example.com!1700000000!1700086399!report-1.xml.gz");

    report.metadata.report_id = "a!b/c\\d:e\r\nf".to_owned();
    report.metadata.contact_email = "x@re!ceiver.example".to_owned();
    report.published_policy.domain = String::new();
    assert_eq!(report.file_name(), "re_ceiver.example!_!1700000000!1700086399!a_b_c_d_e__f.xml.gz");
}

#[test]
fn a_report_within_the_limit_is_one_file() {
    for (report, limit) in [(sample_report(3), Some(10 * 1024 * 1024)), (sample_report(500), None)] {
        let files = report.to_files(limit).expect("compressed files");

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, report.file_name());
        assert_eq!(files[0].report, report);
    }
}

#[test]
fn a_report_over_the_limit_is_split_into_parts_that_fit() {
    for (record_count, limit, max_size) in [(2000, 20_000, (20_000 - 4096) / 4 * 3), (300, 10, 1024)] {
        let report = sample_report(record_count);

        let files = report.to_files(Some(limit)).expect("compressed files");

        let names: HashSet<&str> = files.iter().map(|file| file.name.as_str()).collect();
        let records: Vec<ReportRecord> = files.iter().flat_map(|file| file.report.records.clone()).collect();
        assert!(files.len() > 1);
        assert_eq!(names.len(), files.len());
        assert_eq!(records, report.records);
        assert_eq!(files.iter().map(|file| message_count(&file.report)).sum::<u64>(), message_count(&report));
        for (index, file) in files.iter().enumerate() {
            assert!(file.content.len() <= max_size || file.report.records.len() == 1);
            assert_eq!(file.report.metadata.report_id, format!("report-1.{}", index + 1));
            assert!(file.report.metadata.errors[0].contains("split"));
            assert_eq!(AggregateReport::read(&file.content).as_ref(), Ok(&file.report));
        }
    }
}
