use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::io::Read as _;

use encoding_rs::{Encoding, UTF_8};
use flate2::read::MultiGzDecoder;
use memchr::memmem;
use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesRef, Event};
use time::OffsetDateTime;

use crate::dmarc::{AlignmentMode, DmarcPolicy};
use crate::reports::model::{
    AggregateReport, DkimReportResult, DkimReportStatus, PolicyOverride, PolicyOverrideReason, PublishedPolicy,
    ReportMetadata, ReportRecord, SpfReportResult,
};
use crate::spf::{SpfIdentity, SpfStatus};

pub const MAX_DOCUMENT_LENGTH: usize = 64 * 1024 * 1024;
pub const MAX_ELEMENT_DEPTH: usize = 32;
const MAX_SECTION_ELEMENTS: usize = 10_000;
const MAX_DECLARATION_LENGTH: usize = 256;
const GZIP_SIGNATURE: [u8; 2] = [0x1F, 0x8B];
const ROOT: &str = "feedback";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidReport {
    TooLarge,
    CorruptCompression,
    MalformedDocument,
    TooDeep,
    MissingElement(&'static str),
    InvalidDateRange,
}

#[derive(Debug, Default)]
struct Element {
    name: String,
    text: String,
    children: Vec<Element>,
}

#[derive(Debug, Default)]
struct Document {
    has_root: bool,
    open: Vec<Element>,
    section_elements: usize,
    metadata: Option<ReportMetadata>,
    published_policy: Option<PublishedPolicy>,
    records: Vec<ReportRecord>,
}

impl AggregateReport {
    pub fn read(content: &[u8]) -> Result<Self, InvalidReport> {
        let is_compressed = content.starts_with(&GZIP_SIGNATURE);
        let encoded: Cow<'_, [u8]> = if is_compressed { gunzip(content)?.into() } else { content.into() };
        if encoded.len() > MAX_DOCUMENT_LENGTH {
            return Err(InvalidReport::TooLarge);
        }

        let text = decode(&encoded)?;
        let mut document = Document::default();
        let mut reader = Reader::from_str(&text);
        loop {
            match reader.read_event().map_err(|_| InvalidReport::MalformedDocument)? {
                Event::Start(tag) => document.open_element(tag.local_name().as_ref())?,
                Event::Empty(tag) => {
                    document.open_element(tag.local_name().as_ref())?;
                    document.close_element()?;
                }
                Event::End(_) => document.close_element()?,
                Event::Text(text) => document.add_text(&text.xml10_content())?,
                Event::CData(text) => document.add_text(&text.xml10_content())?,
                Event::GeneralRef(reference) => document.add_text(&referenced_text(&reference)?)?,
                Event::DocType(_) => return Err(InvalidReport::MalformedDocument),
                Event::Comment(_) | Event::Decl(_) | Event::PI(_) => {}
                Event::Eof => return document.finish(),
            }
        }
    }
}

impl Document {
    fn open_element(&mut self, name: &str) -> Result<(), InvalidReport> {
        if self.open.is_empty() && (self.has_root || name != ROOT) {
            return Err(InvalidReport::MalformedDocument);
        }

        if self.open.len() == MAX_ELEMENT_DEPTH {
            return Err(InvalidReport::TooDeep);
        }

        if self.section_elements == MAX_SECTION_ELEMENTS {
            return Err(InvalidReport::TooLarge);
        }

        self.has_root = true;
        self.section_elements += 1;
        self.open.push(Element { name: name.to_owned(), ..Element::default() });
        Ok(())
    }

    fn close_element(&mut self) -> Result<(), InvalidReport> {
        let element = self.open.pop().ok_or(InvalidReport::MalformedDocument)?;
        match self.open.as_mut_slice() {
            [] => Ok(()),
            [_root] => {
                self.section_elements = 0;
                self.add_section(&element)
            }
            [.., parent] => {
                parent.children.push(element);
                Ok(())
            }
        }
    }

    fn add_text(&mut self, text: &str) -> Result<(), InvalidReport> {
        match self.open.as_mut_slice() {
            [] if !text.trim().is_empty() => Err(InvalidReport::MalformedDocument),
            [] | [_] => Ok(()),
            [.., element] => {
                element.text.push_str(text);
                Ok(())
            }
        }
    }

    fn add_section(&mut self, section: &Element) -> Result<(), InvalidReport> {
        match section.name.as_str() {
            "report_metadata" if self.metadata.is_none() => self.metadata = Some(read_metadata(section)?),
            "policy_published" if self.published_policy.is_none() => {
                self.published_policy = Some(read_policy(section));
            }
            "record" => self.records.push(read_record(section)?),
            _ => {}
        }

        Ok(())
    }

    fn finish(self) -> Result<AggregateReport, InvalidReport> {
        if !self.has_root || !self.open.is_empty() {
            return Err(InvalidReport::MalformedDocument);
        }

        Ok(AggregateReport {
            metadata: self.metadata.ok_or(InvalidReport::MissingElement("report_metadata"))?,
            published_policy: self.published_policy.ok_or(InvalidReport::MissingElement("policy_published"))?,
            records: self.records,
        })
    }
}

impl Element {
    fn children<'e>(&'e self, name: &'e str) -> impl Iterator<Item = &'e Self> {
        self.children.iter().filter(move |child| child.name == name)
    }

    fn child(&self, name: &'static str) -> Result<&Self, InvalidReport> {
        self.children(name).next().ok_or(InvalidReport::MissingElement(name))
    }

    fn optional_text(&self, name: &str) -> Option<String> {
        let text = self.children(name).next()?.text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    fn text(&self, name: &str) -> String {
        self.optional_text(name).unwrap_or_default()
    }

    fn number(&self, name: &str) -> Option<u64> {
        let text = self.optional_text(name)?;
        if text.bytes().all(|b| b.is_ascii_digit()) { text.parse().ok() } else { None }
    }

    fn time(&self, name: &str) -> Option<OffsetDateTime> {
        self.number(name)
            .and_then(|seconds| i64::try_from(seconds).ok())
            .and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok())
    }
}

fn read_metadata(section: &Element) -> Result<ReportMetadata, InvalidReport> {
    let range = section.child("date_range")?;
    Ok(ReportMetadata {
        organization_name: section.text("org_name"),
        contact_email: section.text("email"),
        extra_contact_info: section.optional_text("extra_contact_info"),
        report_id: section.text("report_id"),
        begin: range.time("begin").ok_or(InvalidReport::InvalidDateRange)?,
        end: range.time("end").ok_or(InvalidReport::InvalidDateRange)?,
        errors: section.children("error").map(|error| error.text.trim().to_owned()).collect(),
    })
}

fn read_policy(section: &Element) -> PublishedPolicy {
    let policy = read_disposition(section, "p").unwrap_or_default();
    PublishedPolicy {
        domain: section.text("domain"),
        dkim_alignment: AlignmentMode::parse(&section.text("adkim")),
        spf_alignment: AlignmentMode::parse(&section.text("aspf")),
        policy,
        subdomain_policy: read_disposition(section, "sp").unwrap_or(policy),
        percentage: section.number("pct").and_then(|percentage| u8::try_from(percentage).ok()).unwrap_or(100),
        failure_options: section.optional_text("fo").unwrap_or_else(|| "0".to_owned()),
    }
}

fn read_disposition(parent: &Element, name: &str) -> Option<DmarcPolicy> {
    parent.optional_text(name).map(|text| DmarcPolicy::parse(&text).unwrap_or_default())
}

fn read_record(section: &Element) -> Result<ReportRecord, InvalidReport> {
    let row = section.child("row")?;
    let evaluated = row.child("policy_evaluated")?;
    let absent = Element::default();
    let identifiers = section.child("identifiers").unwrap_or(&absent);
    let results = section.child("auth_results").unwrap_or(&absent);
    Ok(ReportRecord {
        source_ip: row.text("source_ip"),
        count: row.number("count").unwrap_or(0),
        header_from: identifiers.text("header_from"),
        envelope_from: identifiers.text("envelope_from"),
        envelope_to: identifiers.optional_text("envelope_to"),
        disposition: read_disposition(evaluated, "disposition").unwrap_or_default(),
        is_dkim_aligned: evaluated.text("dkim") == "pass",
        is_spf_aligned: evaluated.text("spf") == "pass",
        override_reasons: evaluated.children("reason").map(read_override_reason).collect(),
        dkim_results: results.children("dkim").map(read_dkim_result).collect(),
        spf_results: results.children("spf").map(read_spf_result).collect(),
    })
}

fn read_override_reason(reason: &Element) -> PolicyOverrideReason {
    PolicyOverrideReason {
        kind: PolicyOverride::parse(&reason.text("type")),
        comment: reason.optional_text("comment"),
    }
}

fn read_dkim_result(result: &Element) -> DkimReportResult {
    DkimReportResult {
        domain: result.text("domain"),
        selector: result.optional_text("selector"),
        status: DkimReportStatus::parse(&result.text("result")).unwrap_or_default(),
        human_result: result.optional_text("human_result"),
    }
}

fn read_spf_result(result: &Element) -> SpfReportResult {
    SpfReportResult {
        domain: result.text("domain"),
        identity: if result.text("scope") == "helo" { SpfIdentity::Helo } else { SpfIdentity::MailFrom },
        status: SpfStatus::parse(&result.text("result")).unwrap_or_default(),
    }
}

fn gunzip(content: &[u8]) -> Result<Vec<u8>, InvalidReport> {
    let mut document = Vec::new();
    MultiGzDecoder::new(content)
        .take(MAX_DOCUMENT_LENGTH as u64 + 1)
        .read_to_end(&mut document)
        .map_err(|_| InvalidReport::CorruptCompression)?;
    Ok(document)
}

fn decode(document: &[u8]) -> Result<Cow<'_, str>, InvalidReport> {
    let marked = Encoding::for_bom(document).map(|(encoding, _)| encoding);
    let encoding = marked.or_else(|| declared_encoding(document)).unwrap_or(UTF_8);
    let (text, _, had_errors) = encoding.decode(document);
    if had_errors { Err(InvalidReport::MalformedDocument) } else { Ok(text) }
}

fn declared_encoding(document: &[u8]) -> Option<&'static Encoding> {
    const ATTRIBUTE: &[u8] = b"encoding=";
    let start = &document[..document.len().min(MAX_DECLARATION_LENGTH)];
    let declaration = &start[..memmem::find(start, b"?>")?];
    let quoted = &declaration[memmem::find(declaration, ATTRIBUTE)? + ATTRIBUTE.len()..];
    let (quote, label) = quoted.split_first()?;
    Encoding::for_label(label.split(|b| b == quote).next()?)
}

fn referenced_text(reference: &BytesRef<'_>) -> Result<Cow<'static, str>, InvalidReport> {
    match reference.resolve_char_ref().map_err(|_| InvalidReport::MalformedDocument)? {
        Some(character) => Ok(Cow::Owned(character.to_string())),
        None => resolve_predefined_entity(reference).map(Cow::Borrowed).ok_or(InvalidReport::MalformedDocument),
    }
}

impl fmt::Display for InvalidReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("the report is too large"),
            Self::CorruptCompression => f.write_str("the report could not be decompressed"),
            Self::MalformedDocument => f.write_str("the report is not a well-formed aggregate report document"),
            Self::TooDeep => f.write_str("the report nests elements too deeply"),
            Self::MissingElement(name) => write!(f, "the report has no {name} element where one is required"),
            Self::InvalidDateRange => f.write_str("the report has no valid date range"),
        }
    }
}

impl Error for InvalidReport {}
