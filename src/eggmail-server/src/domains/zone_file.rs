use std::fmt::Write as _;

use super::names::lower_case_name;
use super::records::{ExpectedRecord, RecordPurpose, RecordValue};

const MAX_STRING_LENGTH: usize = 255;
const INTRODUCTION: &str = "; Required records decide whether the domain can send; recommended ones improve delivery \
    and give you reports.\n; SPF, DMARC, the inbound MX and the mail app records are shown as comments: \
    add them only if the domain has none, otherwise merge them into the record that exists (two SPF records break SPF, \
    and a second set of MX records splits the domain's mail between two providers).\n";
const NOTHING_TO_AUTHORIZE: &str = "\n; SPF: nothing to authorize, so no record is suggested. Set Api:SpfInclude, \
    Delivery:PublicSendingIp or a fully qualified Hostname to get one.\n";

pub fn report(domain: &str, records: &[ExpectedRecord]) -> String {
    format!(
        "DNS records to create for {domain}. Add them at your DNS provider, then check them in the dashboard (Domains \
         > {domain} > Check DNS).\n\n{}",
        render(domain, records)
    )
}

pub fn render(domain: &str, records: &[ExpectedRecord]) -> String {
    let mut text = format!("; DNS records for {}\n{INTRODUCTION}", lower_case_name(domain));
    for record in records {
        let need = if record.is_required { "required" } else { "recommended" };
        let _ = write!(text, "\n; {} ({need}): {}\n{}\n", record.purpose.label(), record.note, line(record, domain));
    }

    if !records.iter().any(|record| record.purpose == RecordPurpose::Spf) {
        text.push_str(NOTHING_TO_AUTHORIZE);
    }

    text
}

pub fn belongs_in_zone(record: &ExpectedRecord, domain: &str) -> bool {
    match record.value {
        RecordValue::Ptr(_) => false,
        RecordValue::Mx { .. } => {
            let zone = lower_case_name(domain);
            record.host == zone || record.host.strip_suffix(&zone).is_some_and(|rest| rest.ends_with('.'))
        }
        RecordValue::Txt(_) | RecordValue::Cname(_) | RecordValue::Srv { .. } => true,
    }
}

pub fn line(record: &ExpectedRecord, domain: &str) -> String {
    let start = format!("{} {} IN {}", fully_qualified(&record.host), record.ttl, record.value.type_name());
    let line = match &record.value {
        RecordValue::Ptr(name) => return format!("; PTR {} -> {name}", record.host),
        RecordValue::Mx { .. } if !belongs_in_zone(record, domain) => {
            return format!(
                "; MX {} -> {} (published once by whoever runs EggMail, not in this zone)",
                record.host, record.value
            );
        }
        RecordValue::Mx { preference, host } => format!("{start} {preference} {}", fully_qualified(host)),
        RecordValue::Srv { port, host } => format!("{start} 0 1 {port} {}", fully_qualified(host)),
        RecordValue::Cname(target) => format!("{start} {}", fully_qualified(target)),
        RecordValue::Txt(text) => format!("{start} {}", quoted_strings(text)),
    };
    let may_exist_already = matches!(
        record.purpose,
        RecordPurpose::Spf
            | RecordPurpose::Dmarc
            | RecordPurpose::InboundMx
            | RecordPurpose::ImapService
            | RecordPurpose::SubmissionService
    );
    if may_exist_already { format!("; {line}") } else { line }
}

pub fn quoted_strings(text: &str) -> String {
    let mut pieces = vec![String::new()];
    let mut length = 0;
    for character in text.chars() {
        if length + character.len_utf8() > MAX_STRING_LENGTH {
            pieces.push(String::new());
            length = 0;
        }

        length += character.len_utf8();
        let piece = pieces.last_mut().expect("there is always a piece");
        if matches!(character, '"' | '\\') {
            piece.push('\\');
        }

        piece.push(character);
    }

    let quoted: Vec<_> = pieces.iter().map(|piece| format!("\"{piece}\"")).collect();
    quoted.join(" ")
}

fn fully_qualified(name: &str) -> String {
    if name.ends_with('.') { name.to_owned() } else { format!("{name}.") }
}
