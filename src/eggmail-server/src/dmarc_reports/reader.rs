use std::io::Read as _;

use bytes::Bytes;
use eggmail_auth::reports::AggregateReport;
use eggmail_core::ids;
use eggmail_mime::{MessageParts, MimeMessage};
use eggmail_storage::records::{DmarcReport, DmarcReportRow};
use eggmail_storage::stores::config::ConfigStore;
use flate2::read::DeflateDecoder;
use time::OffsetDateTime;
use uuid::Uuid;

use super::StoredPolicy;
use crate::error::Result;

const MOST_DOCUMENTS: usize = 4;
const MOST_ROWS: usize = 5000;
const MOST_COUNTED: i64 = 1_000_000_000;
const LARGEST_DOCUMENT: u64 = 32 * 1024 * 1024;
const LONGEST_TEXT: usize = 255;
const ZIP: &[u8; 4] = b"PK\x03\x04";
const GZIP: &[u8; 2] = b"\x1f\x8b";

pub fn reports_in(raw: &Bytes) -> Vec<AggregateReport> {
    let message = MimeMessage::parse(raw);
    let mut parts = MessageParts::of(&message).attachments;
    if parts.is_empty() {
        parts.push(message.root());
    }

    parts.iter().take(MOST_DOCUMENTS).filter_map(|part| read_document(&part.decoded_body())).collect()
}

fn read_document(content: &[u8]) -> Option<AggregateReport> {
    if content.starts_with(ZIP) {
        return AggregateReport::read(&first_file_in_zip(content)?).ok();
    }

    let is_xml = || {
        let start = &content[..content.len().min(512)];
        String::from_utf8_lossy(start).trim_start_matches('\u{feff}').trim_start().starts_with('<')
    };
    (content.starts_with(GZIP) || is_xml()).then(|| AggregateReport::read(content).ok()).flatten()
}

fn first_file_in_zip(content: &[u8]) -> Option<Vec<u8>> {
    let short = |at: usize| Some(u16::from_le_bytes(content.get(at..at + 2)?.try_into().ok()?));
    let (method, name, extra) = (short(8)?, short(26)?, short(28)?);
    let data = content.get(30 + usize::from(name) + usize::from(extra)..)?;
    let mut document = Vec::new();
    match method {
        0 => {
            let length = u32::from_le_bytes(content.get(18..22)?.try_into().ok()?);
            document.extend_from_slice(data.get(..usize::try_from(length).ok()?)?);
        }
        8 => {
            DeflateDecoder::new(data).take(LARGEST_DOCUMENT).read_to_end(&mut document).ok()?;
        }
        _ => return None,
    }

    Some(document)
}

pub async fn store(
    config: &ConfigStore,
    tenant_id: Uuid,
    report: &AggregateReport,
    now: OffsetDateTime,
) -> Result<bool> {
    let domain = config.find_domain(&report.published_policy.domain).await?;
    let Some(domain) = domain.filter(|domain| domain.tenant_id == tenant_id) else {
        return Ok(false);
    };
    let id = ids::new_id_at(now);
    let stored = DmarcReport {
        id,
        tenant_id,
        domain_id: domain.id,
        reporter: shortened(&report.metadata.organization_name),
        report_name: shortened(&report.metadata.report_id),
        begins_at: report.metadata.begin,
        ends_at: report.metadata.end,
        policy_json: serde_json::to_string(&StoredPolicy::of(&report.published_policy)).unwrap_or_default(),
        received_at: now,
    };
    let result = |is_aligned: bool| if is_aligned { super::PASS } else { super::FAIL }.to_owned();
    let to_row = |(position, record): (usize, &eggmail_auth::reports::ReportRecord)| DmarcReportRow {
        dmarc_report_id: id,
        position: i64::try_from(position).unwrap_or(i64::MAX),
        source: shortened(&record.source_ip),
        message_count: i64::try_from(record.count).unwrap_or(MOST_COUNTED).min(MOST_COUNTED),
        disposition: record.disposition.name().to_owned(),
        dkim: result(record.is_dkim_aligned),
        spf: result(record.is_spf_aligned),
        header_from: shortened(&record.header_from),
    };
    let rows: Vec<DmarcReportRow> = report.records.iter().take(MOST_ROWS).enumerate().map(to_row).collect();
    Ok(config.add_dmarc_report(&stored, &rows).await?)
}

fn shortened(text: &str) -> String {
    text.chars().filter(|character| !character.is_control()).take(LONGEST_TEXT).collect()
}
