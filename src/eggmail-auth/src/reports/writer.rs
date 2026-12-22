use std::io;
use std::io::Write as _;

use flate2::Compression;
use flate2::write::GzEncoder;

use crate::reports::model::{AggregateReport, PublishedPolicy, ReportMetadata, ReportRecord, SpfReportResult};
use crate::reports::xml_writer::{XmlLayout, XmlWriter};
use crate::spf::{SpfIdentity, SpfStatus};

pub const GZIP_MEDIA_TYPE: &str = "application/gzip";
const MESSAGE_OVERHEAD: u64 = 4096;
const MIN_ATTACHMENT_SIZE: u64 = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportFile {
    pub name: String,
    pub content: Vec<u8>,
    pub report: AggregateReport,
}

impl AggregateReport {
    pub fn to_xml(&self, layout: XmlLayout) -> String {
        let mut xml = XmlWriter::starting_document(layout);
        xml.parent("feedback", |xml| {
            xml.element("version", "1.0");
            xml.parent("report_metadata", |xml| write_metadata(xml, &self.metadata));
            xml.parent("policy_published", |xml| write_policy(xml, &self.published_policy));
            for record in &self.records {
                xml.parent("record", |xml| write_record(xml, record));
            }
        });
        xml.finish()
    }

    pub fn to_gzip(&self) -> io::Result<Vec<u8>> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(self.to_xml(XmlLayout::Compact).as_bytes())?;
        encoder.finish()
    }

    pub fn file_name(&self) -> String {
        let contact = &self.metadata.contact_email;
        let receiver = contact.rsplit_once('@').map_or(contact.as_str(), |(_, domain)| domain);
        format!(
            "{}!{}!{}!{}!{}.xml.gz",
            file_name_part(receiver),
            file_name_part(&self.published_policy.domain),
            self.metadata.begin.unix_timestamp(),
            self.metadata.end.unix_timestamp(),
            file_name_part(&self.metadata.report_id)
        )
    }

    pub fn to_files(&self, max_message_size: Option<u64>) -> io::Result<Vec<ReportFile>> {
        let max_size = max_message_size
            .map_or(u64::MAX, |max| (max.saturating_sub(MESSAGE_OVERHEAD) / 4 * 3).max(MIN_ATTACHMENT_SIZE));
        let content = self.to_gzip()?;
        if content.len() as u64 <= max_size || self.records.len() <= 1 {
            return Ok(vec![ReportFile { name: self.file_name(), content, report: self.clone() }]);
        }

        let mut files = Vec::new();
        self.split_into(max_size, &mut files)?;
        Ok(files)
    }

    fn split_into(&self, max_size: u64, files: &mut Vec<ReportFile>) -> io::Result<()> {
        let part = self.as_part(files.len() + 1);
        let content = part.to_gzip()?;
        if content.len() as u64 <= max_size || self.records.len() <= 1 {
            files.push(ReportFile { name: part.file_name(), content, report: part });
            return Ok(());
        }

        let (first, second) = self.records.split_at(self.records.len() / 2);
        for records in [first, second] {
            Self { records: records.to_vec(), ..self.without_records() }.split_into(max_size, files)?;
        }

        Ok(())
    }

    fn without_records(&self) -> Self {
        Self {
            metadata: self.metadata.clone(),
            published_policy: self.published_policy.clone(),
            records: Vec::new(),
        }
    }

    fn as_part(&self, number: usize) -> Self {
        let mut part = self.clone();
        part.metadata.report_id.push_str(&format!(".{number}"));
        part.metadata.errors.push(format!("report split to fit the size limit; this is part {number}"));
        part
    }
}

fn write_metadata(xml: &mut XmlWriter, metadata: &ReportMetadata) {
    xml.element("org_name", &metadata.organization_name);
    xml.element("email", &metadata.contact_email);
    xml.optional_element("extra_contact_info", metadata.extra_contact_info.as_deref());
    xml.element("report_id", &metadata.report_id);
    xml.parent("date_range", |xml| {
        xml.element("begin", &metadata.begin.unix_timestamp().to_string());
        xml.element("end", &metadata.end.unix_timestamp().to_string());
    });
    for error in &metadata.errors {
        xml.element("error", error);
    }
}

fn write_policy(xml: &mut XmlWriter, policy: &PublishedPolicy) {
    xml.element("domain", &policy.domain);
    xml.element("adkim", policy.dkim_alignment.tag());
    xml.element("aspf", policy.spf_alignment.tag());
    xml.element("p", policy.policy.name());
    xml.element("sp", policy.subdomain_policy.name());
    xml.element("pct", &policy.percentage.to_string());
    xml.element("fo", &policy.failure_options);
}

fn write_record(xml: &mut XmlWriter, record: &ReportRecord) {
    xml.parent("row", |xml| {
        xml.element("source_ip", &record.source_ip);
        xml.element("count", &record.count.to_string());
        xml.parent("policy_evaluated", |xml| write_evaluated_policy(xml, record));
    });
    xml.parent("identifiers", |xml| {
        xml.optional_element("envelope_to", record.envelope_to.as_deref());
        xml.element("envelope_from", &record.envelope_from);
        xml.element("header_from", &record.header_from);
    });
    xml.parent("auth_results", |xml| write_authentication_results(xml, record));
}

fn write_evaluated_policy(xml: &mut XmlWriter, record: &ReportRecord) {
    let alignment = |is_aligned: bool| if is_aligned { "pass" } else { "fail" };
    xml.element("disposition", record.disposition.name());
    xml.element("dkim", alignment(record.is_dkim_aligned));
    xml.element("spf", alignment(record.is_spf_aligned));
    for reason in &record.override_reasons {
        xml.parent("reason", |xml| {
            xml.element("type", reason.kind.name());
            xml.optional_element("comment", reason.comment.as_deref());
        });
    }
}

fn write_authentication_results(xml: &mut XmlWriter, record: &ReportRecord) {
    for result in &record.dkim_results {
        xml.parent("dkim", |xml| {
            xml.element("domain", &result.domain);
            xml.optional_element("selector", result.selector.as_deref());
            xml.element("result", result.status.name());
            xml.optional_element("human_result", result.human_result.as_deref());
        });
    }

    if record.spf_results.is_empty() {
        let (identity, status) = (SpfIdentity::MailFrom, SpfStatus::None);
        write_spf_result(xml, &SpfReportResult { domain: record.envelope_from.clone(), identity, status });
    }

    for result in &record.spf_results {
        write_spf_result(xml, result);
    }
}

fn write_spf_result(xml: &mut XmlWriter, result: &SpfReportResult) {
    xml.parent("spf", |xml| {
        xml.element("domain", &result.domain);
        xml.element("scope", if result.identity == SpfIdentity::Helo { "helo" } else { "mfrom" });
        xml.element("result", result.status.name());
    });
}

fn file_name_part(text: &str) -> String {
    let is_safe = |c: char| matches!(c, ' '..='~') && !r#"!/\:*?"<>|"#.contains(c);
    let part: String = text.chars().map(|c| if is_safe(c) { c } else { '_' }).collect();
    if part.is_empty() { "_".to_owned() } else { part }
}
