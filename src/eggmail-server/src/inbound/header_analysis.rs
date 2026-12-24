use std::ops::Range;

use eggmail_auth::authentication_results::should_remove_on_ingress;
use eggmail_dsn::ForwardHopMarker;
use eggmail_dsn::forward_hops::HEADER_NAME as HOPS_HEADER_NAME;
use eggmail_mime::header_list::trim_blanks;
use eggmail_mime::{AddressList, HeaderId, HeaderList, Mailbox, MimeAnomalies, MimeHeader, MimeLimits, encoded_words};
use eggmail_storage::rules::inbound_text::{MAX_SUBJECT_LENGTH, is_bidi_control};

use super::from_ambiguity::candidate_domains;
use crate::domains::names;

pub const MAX_FROM_DOMAINS: usize = 3;
const MAX_LENIENT_NAME_LENGTH: usize = 64;
const MAX_SUBJECT_BYTES: usize = 4096;
const AUTHENTICATION_RESULTS: &str = "authentication-results";
const OWN_PREFIX: &str = "x-eggmail-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderProblem {
    StartsWithWhiteSpace,
    TooLarge,
    TooManyFromDomains,
}

#[derive(Debug, Default)]
pub struct HeaderAnalysis {
    pub problem: Option<HeaderProblem>,
    pub received_count: usize,
    pub from_domains: Vec<String>,
    pub subject: Option<String>,
    has_invalid_from: bool,
    removed: Vec<Range<usize>>,
}

struct HopField {
    range: Range<usize>,
    hops: Option<u16>,
}

struct Analyzer<'m> {
    own_ids: &'m [&'m str],
    marker: &'m ForwardHopMarker,
    body: &'m [u8],
    body_hash: Option<String>,
    has_subject: bool,
    hop_fields: Vec<HopField>,
    analysis: HeaderAnalysis,
}

impl HeaderAnalysis {
    pub fn of(message: &[u8], own_ids: &[&str], marker: &ForwardHopMarker) -> Self {
        if message.first().is_some_and(|first| matches!(first, b' ' | b'\t')) {
            return Self { problem: Some(HeaderProblem::StartsWithWhiteSpace), ..Self::default() };
        }

        let headers = HeaderList::parse(message);
        if headers.anomalies().has_any(MimeAnomalies::TOO_MANY_HEADERS | MimeAnomalies::HEADER_BLOCK_TOO_LARGE) {
            return Self { problem: Some(HeaderProblem::TooLarge), ..Self::default() };
        }

        let mut analyzer = Analyzer {
            own_ids,
            marker,
            body: headers.body(),
            body_hash: None,
            has_subject: false,
            hop_fields: Vec::new(),
            analysis: Self::default(),
        };
        for header in headers.iter() {
            analyzer.add(header);
        }

        analyzer.finish()
    }

    pub fn has_usable_from(&self) -> bool {
        !self.has_invalid_from && !self.from_domains.is_empty()
    }

    pub fn compose(&self, added_fields: &[u8], message: &[u8]) -> Vec<u8> {
        let mut composed = Vec::with_capacity(added_fields.len() + message.len());
        composed.extend_from_slice(added_fields);
        let mut position = 0;
        for removed in &self.removed {
            composed.extend_from_slice(&message[position..removed.start]);
            position = removed.end;
        }

        composed.extend_from_slice(&message[position..]);
        composed
    }

    fn add_from(&mut self, header: &MimeHeader<'_>) {
        if self.problem.is_some() {
            return;
        }

        let limits = MimeLimits::default();
        let value = header.value_up_to(limits.max_header_value_bytes);
        let addresses = AddressList::parse_with(&value, &limits);
        self.has_invalid_from |= addresses.is_empty();
        let mut named_here = Vec::new();
        for mailbox in addresses.mailboxes() {
            let Some(domain) = domain_of(mailbox) else {
                self.has_invalid_from |= mailbox.addr_spec().contains('@');
                continue;
            };
            if !self.from_domains.contains(&domain) {
                if self.from_domains.len() == MAX_FROM_DOMAINS {
                    self.problem = Some(HeaderProblem::TooManyFromDomains);
                    return;
                }

                self.from_domains.push(domain.clone());
            }

            named_here.push(domain);
        }

        self.has_invalid_from |= candidate_domains(&value).iter().any(|candidate| !named_here.contains(candidate));
    }
}

impl Analyzer<'_> {
    fn add(&mut self, header: &MimeHeader<'_>) {
        let raw = header.raw();
        let field_name = raw.split(|byte| *byte == b':').next().unwrap_or(raw);
        let lenient_name = lenient_name_of(field_name);
        let has_proper_name = !header.is_malformed() && is_proper_name(trim_blanks(field_name));
        if lenient_name.starts_with(AUTHENTICATION_RESULTS)
            && (header.is_malformed() || lenient_name == AUTHENTICATION_RESULTS)
        {
            let is_foreign = has_proper_name
                && header.name_is(AUTHENTICATION_RESULTS)
                && !should_remove_on_ingress(&header.value(), self.own_ids);
            if !is_foreign {
                self.remove(header);
            }

            return;
        }

        if lenient_name.starts_with(OWN_PREFIX) {
            if has_proper_name && header.name_is(HOPS_HEADER_NAME) {
                self.add_hop_field(header);
            } else {
                self.remove(header);
            }

            return;
        }

        if header.is_malformed() {
            return;
        }

        match header.id() {
            HeaderId::Received => self.analysis.received_count += 1,
            HeaderId::From => self.analysis.add_from(header),
            HeaderId::Subject if !self.has_subject => {
                self.has_subject = true;
                self.analysis.subject = readable_subject(header);
            }
            _ => {}
        }
    }

    fn add_hop_field(&mut self, header: &MimeHeader<'_>) {
        let body = self.body;
        let body_hash = self.body_hash.get_or_insert_with(|| ForwardHopMarker::body_hash(body));
        let hops = self.marker.verify(&header.value(), body_hash);
        self.hop_fields.push(HopField { range: header.offset()..header.end(), hops });
    }

    fn remove(&mut self, header: &MimeHeader<'_>) {
        self.analysis.removed.push(header.offset()..header.end());
    }

    fn finish(mut self) -> HeaderAnalysis {
        let most_hops = self.hop_fields.iter().filter_map(|field| field.hops).max();
        let kept = self.hop_fields.iter().position(|field| most_hops.is_some() && field.hops == most_hops);
        for (index, field) in self.hop_fields.into_iter().enumerate() {
            if Some(index) != kept {
                self.analysis.removed.push(field.range);
            }
        }

        self.analysis.removed.sort_by_key(|range| range.start);
        self.analysis
    }
}

fn domain_of(mailbox: &Mailbox) -> Option<String> {
    if let Some(domain) = mailbox.domain() {
        return Some(domain.to_lowercase());
    }

    let candidates = candidate_domains(mailbox.addr_spec());
    let [only] = candidates.as_slice() else {
        return None;
    };
    names::normalize(only).map(|domain| domain.to_lowercase())
}

fn lenient_name_of(field_name: &[u8]) -> String {
    let kept = field_name.iter().filter(|byte| byte.is_ascii_alphanumeric() || **byte == b'-');
    kept.take(MAX_LENIENT_NAME_LENGTH).map(|byte| char::from(byte.to_ascii_lowercase())).collect()
}

fn is_proper_name(name: &[u8]) -> bool {
    !name.is_empty() && name.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

fn readable_subject(header: &MimeHeader<'_>) -> Option<String> {
    let value = header.value_up_to(MAX_SUBJECT_BYTES);
    let decoded = encoded_words::decode(&value);
    let is_hidden = |character: char| character.is_control() || is_bidi_control(character);
    let visible = decoded.chars().map(|character| if is_hidden(character) { ' ' } else { character });
    let subject: String = visible.take(MAX_SUBJECT_LENGTH).collect();
    let subject = subject.trim();
    (!subject.is_empty()).then(|| subject.to_owned())
}
