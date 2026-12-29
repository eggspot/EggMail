use std::fmt;

use eggmail_core::EmailAddress;

use crate::anomalies::MimeAnomalies;
use crate::encoded_words;
use crate::error::MimeError;
use crate::field_scanner::{is_whitespace, quoted_content, skip_cfws, skip_comment, skip_quoted, unescape};
use crate::folding::validate_value;
use crate::header_list::MimeHeader;
use crate::limits::MimeLimits;
use crate::parameters::append_quoted;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    display_name: Option<String>,
    address: Result<EmailAddress, String>,
}

impl Mailbox {
    pub fn new(display_name: Option<&str>, address: EmailAddress) -> Result<Self, MimeError> {
        if address.is_null() {
            return Err(MimeError::cannot_build("A mailbox needs a non-null address."));
        }

        Ok(Self::with_name(display_name.unwrap_or_default().trim(), Ok(address)))
    }

    pub fn create(display_name: Option<&str>, address: &str) -> Result<Self, MimeError> {
        let address = EmailAddress::parse(address, true)
            .map_err(|_| MimeError::cannot_build(format!("Invalid mailbox: {address}")))?;
        Self::new(display_name, address)
    }

    pub fn parse(text: &str) -> Option<Self> {
        match AddressList::parse(text).items.as_slice() {
            [AddressItem::Mailbox(mailbox)] if mailbox.is_valid() => Some(mailbox.clone()),
            _ => None,
        }
    }

    fn with_name(display_name: &str, address: Result<EmailAddress, String>) -> Self {
        let display_name = Some(display_name).filter(|name| !name.is_empty()).map(str::to_owned);
        Self { display_name, address }
    }

    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }

    pub fn address(&self) -> Option<&EmailAddress> {
        self.address.as_ref().ok()
    }

    pub fn addr_spec(&self) -> &str {
        match &self.address {
            Ok(address) => address.as_str(),
            Err(text) => text,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.address.is_ok()
    }

    pub fn domain(&self) -> Option<&str> {
        self.address().map(EmailAddress::domain)
    }

    pub fn to_header_value(&self, allow_utf8: bool) -> Result<String, MimeError> {
        let address = self
            .address
            .as_ref()
            .map_err(|text| MimeError::cannot_build(format!("Cannot format an invalid address: {text}")))?;
        if address.requires_smtp_utf8() && !allow_utf8 {
            return Err(MimeError::cannot_build("The address needs SMTPUTF8 (non-ASCII local part)."));
        }

        match &self.display_name {
            None => Ok(address.to_string()),
            Some(name) => Ok(format!("{} <{address}>", format_phrase(name, allow_utf8)?)),
        }
    }
}

impl fmt::Display for Mailbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.display_name {
            None => f.write_str(self.addr_spec()),
            Some(name) => write!(f, "{name} <{}>", self.addr_spec()),
        }
    }
}

pub(crate) fn format_phrase(name: &str, allow_utf8: bool) -> Result<String, MimeError> {
    validate_value("display name", name, true)?;
    if (!name.is_ascii() && !allow_utf8) || name.contains("=?") {
        return Ok(encoded_words::encode_words(name));
    }

    let is_atom_char =
        |c: char| c.is_ascii_alphanumeric() || !c.is_ascii() || c == ' ' || "!#$%&'*+-/=?^_`{|}~".contains(c);
    let is_plain_phrase = !name.is_empty()
        && name.chars().all(is_atom_char)
        && !name.starts_with(' ')
        && !name.ends_with(' ')
        && !name.contains("  ");
    if is_plain_phrase {
        return Ok(name.to_owned());
    }

    let mut quoted = String::with_capacity(name.len() + 2);
    append_quoted(&mut quoted, name);
    Ok(quoted)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailboxGroup {
    pub name: String,
    pub members: Vec<Mailbox>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressItem {
    Mailbox(Mailbox),
    Group(MailboxGroup),
}

impl AddressItem {
    fn mailboxes(&self) -> &[Mailbox] {
        match self {
            Self::Mailbox(mailbox) => std::slice::from_ref(mailbox),
            Self::Group(group) => &group.members,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommonDomain {
    NoValidMailbox,
    Single(String),
    Multiple(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AddressList {
    items: Vec<AddressItem>,
    anomalies: MimeAnomalies,
}

impl AddressList {
    pub fn parse(value: &str) -> Self {
        Self::parse_with(value, &MimeLimits::default())
    }

    pub fn parse_with(value: &str, limits: &MimeLimits) -> Self {
        let mut parser = Parser { text: value, pos: 0, mailboxes: 0, limits, anomalies: MimeAnomalies::NONE };
        let items = parser.items();
        Self { items, anomalies: parser.anomalies }
    }

    pub fn from_header(header: &MimeHeader<'_>, limits: &MimeLimits) -> Self {
        Self::parse_with(&header.value_up_to(limits.max_header_value_bytes), limits)
    }

    pub fn items(&self) -> &[AddressItem] {
        &self.items
    }

    pub fn anomalies(&self) -> MimeAnomalies {
        self.anomalies
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn mailboxes(&self) -> impl Iterator<Item = &Mailbox> {
        self.items.iter().flat_map(AddressItem::mailboxes)
    }

    pub fn mailbox_count(&self) -> usize {
        self.mailboxes().count()
    }

    pub fn common_domain(&self) -> CommonDomain {
        let mut domains = self.mailboxes().filter_map(Mailbox::domain);
        let Some(first) = domains.next() else {
            return CommonDomain::NoValidMailbox;
        };
        let domain = first.to_ascii_lowercase();
        if domains.all(|other| other.eq_ignore_ascii_case(first)) {
            CommonDomain::Single(domain)
        } else {
            CommonDomain::Multiple(domain)
        }
    }
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
    mailboxes: usize,
    limits: &'a MimeLimits,
    anomalies: MimeAnomalies,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<u8> {
        self.pos = skip_cfws(self.text, self.pos);
        self.text.as_bytes().get(self.pos).copied()
    }

    fn items(&mut self) -> Vec<AddressItem> {
        let mut items = Vec::new();
        while let Some(next) = self.peek() {
            if matches!(next, b',' | b';') {
                self.pos += 1;
                continue;
            }

            if self.is_full() {
                break;
            }

            items.push(match find_group_colon(self.text, self.pos) {
                Some(colon) => AddressItem::Group(self.group(colon)),
                None => AddressItem::Mailbox(self.mailbox()),
            });
        }

        items
    }

    fn is_full(&mut self) -> bool {
        let full = self.mailboxes >= self.limits.max_addresses;
        if full {
            self.anomalies |= MimeAnomalies::TOO_MANY_ADDRESSES;
        }

        full
    }

    fn group(&mut self, colon: usize) -> MailboxGroup {
        let phrase = collect_phrase(&self.text[self.pos..colon]);
        let name = decode_name(&phrase, &mut self.anomalies);
        self.pos = colon + 1;
        let mut members = Vec::new();
        while let Some(next) = self.peek() {
            match next {
                b';' => {
                    self.pos += 1;
                    break;
                }
                b',' => self.pos += 1,
                _ if self.is_full() => {
                    self.pos = self.text.len();
                    break;
                }
                _ => members.push(self.mailbox()),
            }
        }

        MailboxGroup { name, members }
    }

    fn mailbox(&mut self) -> Mailbox {
        let end = find_element_end(self.text, self.pos);
        let element = &self.text[self.pos..end];
        self.pos = end;
        self.mailboxes += 1;
        parse_element(element, &mut self.anomalies)
    }
}

fn find_group_colon(text: &str, start: usize) -> Option<usize> {
    let mut pos = start;
    loop {
        match text.as_bytes().get(pos)? {
            b':' => return Some(pos),
            b'"' => pos = skip_quoted(text, pos),
            b'(' => pos = skip_comment(text, pos),
            b'<' | b'@' | b',' | b';' => return None,
            _ => pos += 1,
        }
    }
}

fn find_element_end(text: &str, start: usize) -> usize {
    let mut pos = start;
    while let Some(byte) = text.as_bytes().get(pos) {
        match byte {
            b',' | b';' => return pos,
            b'"' => pos = skip_quoted(text, pos),
            b'(' => pos = skip_comment(text, pos),
            b'<' => pos = skip_angle_address(text, pos),
            _ => pos += 1,
        }
    }

    text.len()
}

fn skip_angle_address(text: &str, opening: usize) -> usize {
    let mut pos = opening + 1;
    while let Some(byte) = text.as_bytes().get(pos) {
        match byte {
            b'>' => return pos + 1,
            b'"' => pos = skip_quoted(text, pos),
            _ => pos += 1,
        }
    }

    text.len()
}

fn append_word(phrase: &mut String, word: &str) {
    if !phrase.is_empty() {
        phrase.push(' ');
    }

    phrase.push_str(word);
}

fn end_of_word(text: &str, start: usize) -> usize {
    text.as_bytes()[start..]
        .iter()
        .position(|b| is_whitespace(*b) || matches!(b, b'"' | b'(' | b'<'))
        .map_or(text.len(), |n| start + n)
}

fn comment_content(text: &str, opening: usize, end: usize) -> &str {
    let content = &text[opening + 1..end];
    content.strip_suffix(')').unwrap_or(content)
}

fn parse_element(element: &str, anomalies: &mut MimeAnomalies) -> Mailbox {
    let mut phrase = String::new();
    let mut last_comment = None;
    let mut angle: Option<&str> = None;
    let mut pos = 0;
    while let Some(&byte) = element.as_bytes().get(pos) {
        let start = pos;
        match byte {
            _ if is_whitespace(byte) => pos += 1,
            b'(' => {
                pos = skip_comment(element, pos);
                last_comment = Some(unescape(comment_content(element, start, pos)).into_owned());
            }
            b'<' => {
                pos = skip_angle_address(element, pos);
                let content = &element[start + 1..pos];
                let closed = content.strip_suffix('>');
                if angle.is_some() || closed.is_none() {
                    *anomalies |= MimeAnomalies::INVALID_ADDRESS;
                }

                angle = angle.or(Some(closed.unwrap_or(content)));
            }
            _ => {
                let word = if byte == b'"' {
                    pos = skip_quoted(element, pos);
                    unescape(quoted_content(element, start, pos))
                } else {
                    pos = end_of_word(element, pos);
                    element[start..pos].into()
                };
                if angle.is_none() {
                    append_word(&mut phrase, &word);
                } else {
                    *anomalies |= MimeAnomalies::INVALID_ADDRESS;
                }
            }
        }
    }

    let comment_name = last_comment.map(|comment| decode_name(&comment, anomalies)).unwrap_or_default();
    match angle {
        Some(angle) => {
            let name = if phrase.is_empty() { comment_name } else { decode_name(&phrase, anomalies) };
            make_mailbox(&name, strip_route(angle), anomalies)
        }
        None => parse_bare_address(element, &comment_name, anomalies),
    }
}

fn parse_bare_address(element: &str, comment_name: &str, anomalies: &mut MimeAnomalies) -> Mailbox {
    let runs = split_runs(element);
    let with_at: Vec<usize> = (0..runs.len()).filter(|index| runs[*index].contains('@')).collect();
    match (runs.as_slice(), with_at.as_slice()) {
        ([], _) => {
            *anomalies |= MimeAnomalies::INVALID_ADDRESS;
            Mailbox::with_name(comment_name, Err(String::new()))
        }
        ([only], _) => make_mailbox(comment_name, only, anomalies),
        (_, [address]) => {
            *anomalies |= MimeAnomalies::INVALID_ADDRESS;
            let mut name = String::new();
            for (index, run) in runs.iter().enumerate() {
                if index != *address {
                    append_word(&mut name, run.trim_matches('"'));
                }
            }

            let name = decode_name(&name, anomalies);
            make_mailbox(&name, &runs[*address], anomalies)
        }
        _ => make_mailbox(comment_name, &runs.concat(), anomalies),
    }
}

fn split_runs(element: &str) -> Vec<String> {
    let mut runs: Vec<String> = Vec::new();
    let mut run_ended = true;
    let mut pos = 0;
    while let Some(&byte) = element.as_bytes().get(pos) {
        let start = pos;
        if is_whitespace(byte) || byte == b'(' {
            pos = if byte == b'(' { skip_comment(element, pos) } else { pos + 1 };
            run_ended = true;
            continue;
        }

        pos = if byte == b'"' { skip_quoted(element, pos) } else { end_of_run_piece(element, pos) };
        let piece = &element[start..pos];
        let joins = |c: char| matches!(c, '.' | '@');
        match runs.last_mut() {
            Some(last) if !run_ended || last.ends_with(joins) || piece.starts_with(joins) => last.push_str(piece),
            _ => runs.push(piece.to_owned()),
        }

        run_ended = false;
    }

    runs
}

fn end_of_run_piece(text: &str, start: usize) -> usize {
    text.as_bytes()[start..]
        .iter()
        .position(|b| is_whitespace(*b) || matches!(b, b'"' | b'('))
        .map_or(text.len(), |n| start + n)
}

fn make_mailbox(display_name: &str, addr_spec: &str, anomalies: &mut MimeAnomalies) -> Mailbox {
    let spec = without_comments_and_blanks(addr_spec);
    let address = EmailAddress::parse(&spec, true).map_err(|_| {
        *anomalies |= MimeAnomalies::INVALID_ADDRESS;
        spec
    });
    Mailbox::with_name(display_name, address)
}

fn without_comments_and_blanks(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(&byte) = text.as_bytes().get(pos) {
        let start = pos;
        match byte {
            b'(' => pos = skip_comment(text, pos),
            _ if is_whitespace(byte) => pos += 1,
            _ => {
                pos = if byte == b'"' { skip_quoted(text, pos) } else { end_of_run_piece(text, pos) };
                result.push_str(&text[start..pos]);
            }
        }
    }

    result
}

fn strip_route(angle: &str) -> &str {
    let is_route = angle.trim_start_matches([' ', '\t']).starts_with('@');
    match angle.split_once(':') {
        Some((_, address)) if is_route => address,
        _ => angle,
    }
}

fn collect_phrase(text: &str) -> String {
    let mut phrase = String::new();
    let mut pos = 0;
    while let Some(&byte) = text.as_bytes().get(pos) {
        let start = pos;
        match byte {
            _ if is_whitespace(byte) => pos += 1,
            b'(' => pos = skip_comment(text, pos),
            b'"' => {
                pos = skip_quoted(text, pos);
                append_word(&mut phrase, &unescape(quoted_content(text, start, pos)));
            }
            _ => {
                pos = end_of_run_piece(text, pos);
                append_word(&mut phrase, &text[start..pos]);
            }
        }
    }

    phrase
}

fn decode_name(raw: &str, anomalies: &mut MimeAnomalies) -> String {
    encoded_words::decode_noting(raw, anomalies).trim().to_owned()
}
