use std::io::Write as _;

use eggmail_auth::dmarc::DmarcPolicy;
use eggmail_auth::reports::reader::{MAX_DOCUMENT_LENGTH, MAX_ELEMENT_DEPTH};
use eggmail_auth::reports::{AggregateReport, DkimReportStatus, InvalidReport, PolicyOverride, XmlLayout};
use eggmail_auth::spf::{SpfIdentity, SpfStatus};
use eggmail_testkit::{Random, finishes_within_a_minute};
use flate2::Compression;
use flate2::write::GzEncoder;

use crate::reports::support::sample_report;

const METADATA: &str = "<report_metadata><org_name>o</org_name><email>e@x</email><report_id>1</report_id>\
    <date_range><begin>1</begin><end>2</end></date_range></report_metadata>";
const POLICY: &str = "<policy_published><domain>example.com</domain><p>none</p></policy_published>";

fn read(xml: &str) -> Result<AggregateReport, InvalidReport> {
    AggregateReport::read(xml.as_bytes())
}

fn feedback(content: &str) -> String {
    format!("<feedback>{METADATA}{POLICY}{content}</feedback>")
}

#[test]
fn written_reports_are_read_back() {
    let mut with_errors = sample_report(1);
    with_errors.metadata.errors = vec!["e1".to_owned(), "e2".to_owned()];
    for report in [sample_report(4), sample_report(0), with_errors] {
        for layout in [XmlLayout::Indented, XmlLayout::Compact] {
            assert_eq!(read(&report.to_xml(layout)), Ok(report.clone()));
        }

        assert_eq!(AggregateReport::read(&report.to_gzip().expect("a compressed report")), Ok(report));
    }
}

#[test]
fn a_report_with_a_namespace_and_without_optional_elements_is_read() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8" ?>
        <feedback xmlns="http://dmarc.org/dmarc-xml/0.1">
          <report_metadata>
            <org_name>google.com</org_name>
            <email>noreply-dmarc-support@google.com</email>
            <report_id>1234567890</report_id>
            <date_range><begin>1700000000</begin><end>1700086399</end></date_range>
          </report_metadata>
          <policy_published>
            <domain>example.com</domain>
            <p>quarantine</p>
          </policy_published>
          <record>
            <row>
              <source_ip>2001:db8::1</source_ip>
              <count>7</count>
              <policy_evaluated><disposition>none</disposition><dkim>pass</dkim><spf>fail</spf></policy_evaluated>
            </row>
            <identifiers><header_from>example.com</header_from></identifiers>
            <auth_results>
              <dkim><domain>example.com</domain><result>pass</result><selector>s1</selector></dkim>
              <spf><domain>example.com</domain><result>fail</result></spf>
              <unknown>ignored</unknown>
            </auth_results>
          </record>
        </feedback>"#;

    let report = read(xml).expect("a readable report");

    let record = &report.records[0];
    assert_eq!(report.metadata.organization_name, "google.com");
    assert_eq!(report.metadata.begin.unix_timestamp(), 1_700_000_000);
    assert_eq!(report.published_policy.policy, DmarcPolicy::Quarantine);
    assert_eq!(report.published_policy.subdomain_policy, DmarcPolicy::Quarantine);
    assert_eq!(report.published_policy.percentage, 100);
    assert_eq!(report.published_policy.failure_options, "0");
    assert_eq!((report.records.len(), record.source_ip.as_str(), record.count), (1, "2001:db8::1", 7));
    assert_eq!((record.is_dkim_aligned, record.is_spf_aligned), (true, false));
    assert_eq!(record.dkim_results[0].selector.as_deref(), Some("s1"));
    assert_eq!(record.spf_results[0].status, SpfStatus::Fail);
    assert_eq!(record.spf_results[0].identity, SpfIdentity::MailFrom);
    assert_eq!(record.envelope_from, "");
}

#[test]
fn prefixed_names_character_data_and_references_are_read() {
    let xml = feedback("").replace("<org_name>o<", "<org_name><![CDATA[A & ]]>B &amp; &#67;&#x44;<");
    let prefixed = xml.replace("</", "\0").replace('<', "<r:").replace('\0', "</r:").replace("<r:!", "<!");

    for xml in [xml, prefixed.replace("<r:feedback>", "<r:feedback xmlns:r=\"urn:x\">")] {
        assert_eq!(read(&xml).expect("a readable report").metadata.organization_name, "A & B & CD");
    }
}

#[test]
fn other_declared_encodings_are_read() {
    let xml = format!("<?xml version=\"1.0\" encoding=\"iso-8859-1\"?>{}", feedback("").replace(">o<", ">café<"));
    let latin: Vec<u8> = xml.chars().map(|c| u8::try_from(u32::from(c)).expect("a Latin-1 character")).collect();
    let utf_16: Vec<u8> = "\u{FEFF}".encode_utf16().chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();

    for document in [latin, utf_16] {
        let report = AggregateReport::read(&document).expect("a readable report");
        assert_eq!(report.metadata.organization_name, "café");
    }
}

#[test]
fn unknown_keywords_have_a_neutral_meaning() {
    let record = "<record><row><policy_evaluated><disposition>odd</disposition>\
        <reason><type>odd</type></reason></policy_evaluated></row>\
        <auth_results><dkim><result>odd</result></dkim><spf><result>odd</result></spf></auth_results></record>";

    let report = read(&feedback(record)).expect("a readable report");

    let record = &report.records[0];
    assert_eq!(record.count, 0);
    assert_eq!(record.disposition, DmarcPolicy::None);
    assert_eq!(record.override_reasons[0].kind, PolicyOverride::Other);
    assert_eq!(record.dkim_results[0].status, DkimReportStatus::None);
    assert_eq!(record.spf_results[0].status, SpfStatus::None);
}

#[test]
fn malformed_reports_are_refused() {
    let with_metadata = |metadata: &str| format!("<feedback><report_metadata>{metadata}</report_metadata>{POLICY}</feedback>");
    let documents = [
        (String::new(), InvalidReport::MalformedDocument),
        ("not xml".to_owned(), InvalidReport::MalformedDocument),
        ("<feedback>".to_owned(), InvalidReport::MalformedDocument),
        (format!("{}<feedback/>", feedback("")), InvalidReport::MalformedDocument),
        (format!("{}text", feedback("")), InvalidReport::MalformedDocument),
        ("<other><report_metadata/></other>".to_owned(), InvalidReport::MalformedDocument),
        (feedback("&unknown;"), InvalidReport::MalformedDocument),
        (feedback("<a></b>"), InvalidReport::MalformedDocument),
        ("<feedback/>".to_owned(), InvalidReport::MissingElement("report_metadata")),
        (format!("<feedback>{METADATA}</feedback>"), InvalidReport::MissingElement("policy_published")),
        (with_metadata(""), InvalidReport::MissingElement("date_range")),
        (feedback("<record/>"), InvalidReport::MissingElement("row")),
        (feedback("<record><row/></record>"), InvalidReport::MissingElement("policy_evaluated")),
        (
            with_metadata("<date_range><begin>x</begin><end>y</end></date_range>"),
            InvalidReport::InvalidDateRange,
        ),
        (
            with_metadata("<date_range><begin>99999999999999</begin><end>2</end></date_range>"),
            InvalidReport::InvalidDateRange,
        ),
    ];
    for (xml, expected) in documents {
        assert_eq!(read(&xml), Err(expected), "{xml}");
    }
}

#[test]
fn document_type_declarations_are_refused() {
    let external = "<?xml version=\"1.0\"?><!DOCTYPE feedback [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]>\
        <feedback><report_metadata><org_name>&xxe;</org_name></report_metadata></feedback>";
    let expanding = "<!DOCTYPE lolz [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;\">]><lolz>&b;&b;</lolz>";

    for xml in [external, expanding] {
        assert_eq!(read(xml), Err(InvalidReport::MalformedDocument));
    }
}

#[test]
fn damaged_compression_is_refused() {
    let compressed = sample_report(50).to_gzip().expect("a compressed report");
    let mut corrupt = compressed.clone();
    corrupt[compressed.len() / 2] ^= 0xFF;

    for content in [&compressed[..compressed.len() / 2], &corrupt, &[0x1F, 0x8B]] {
        assert!(AggregateReport::read(content).is_err());
    }
}

#[test]
fn a_decompression_bomb_is_refused() {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    let block = vec![b' '; 1024 * 1024];
    encoder.write_all(b"<feedback>").expect("compressed text");
    for _ in 0..MAX_DOCUMENT_LENGTH / block.len() + 2 {
        encoder.write_all(&block).expect("compressed text");
    }

    let bomb = encoder.finish().expect("compressed text");

    assert!(bomb.len() < 1024 * 1024);
    assert_eq!(AggregateReport::read(&bomb), Err(InvalidReport::TooLarge));
}

#[test]
fn deep_nesting_is_refused_without_reading_it_all() {
    let depth = 300_000;
    let nested = feedback(&format!("<x>{}x{}</x>", "<a>".repeat(depth), "</a>".repeat(depth)));

    let result = finishes_within_a_minute(move || read(&nested));

    assert_eq!(result, Err(InvalidReport::TooDeep));
}

#[test]
fn nesting_within_the_limit_is_read() {
    let nested = |depth: usize| feedback(&format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth)));

    assert!(read(&nested(MAX_ELEMENT_DEPTH - 1)).is_ok());
    assert_eq!(read(&nested(MAX_ELEMENT_DEPTH)), Err(InvalidReport::TooDeep));
}

#[test]
fn a_section_with_too_many_elements_is_refused() {
    let many = |count: usize| feedback(&format!("<x>{}</x>", "<a/>".repeat(count)));

    assert!(read(&many(5_000)).is_ok());
    assert_eq!(read(&many(20_000)), Err(InvalidReport::TooLarge));
}

#[test]
fn changed_reports_are_read_or_refused() {
    let xml = sample_report(3).to_xml(XmlLayout::Compact).into_bytes();
    let compressed = sample_report(3).to_gzip().expect("a compressed report");
    let mut random = Random::new(7012);
    for round in 0..3_000 {
        let mut content = if round % 3 == 0 { compressed.clone() } else { xml.clone() };
        for _ in 0..random.in_range(1..6) {
            let position = random.below(content.len());
            match random.below(3) {
                0 => content[position] = random.byte(),
                1 => {
                    content.remove(position);
                }
                _ => content.insert(position, *random.pick(b"<>&;/=\"' \0a")),
            }
        }

        if let Ok(report) = AggregateReport::read(&content) {
            assert!(report.records.len() <= 3);
        }
    }
}
