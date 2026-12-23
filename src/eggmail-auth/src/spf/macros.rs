use std::fmt;
use std::mem::take;
use std::net::IpAddr;

use crate::spf::domain_names::normalize_expanded;
use crate::spf::record::SpfSyntaxError;

const DELIMITERS: &str = ".-+,/_=";
const DEFAULT_DELIMITER: &str = ".";
const DEFAULT_LOCAL_PART: &str = "postmaster";
const UNKNOWN: &str = "unknown";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroKind {
    DomainSpec,
    Explanation,
    ModifierValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroContext {
    pub sender: String,
    pub local_part: String,
    pub sender_domain: String,
    pub domain: String,
    pub client_ip: IpAddr,
    pub helo_domain: String,
    pub validated_domain: String,
    pub receiving_host: String,
    pub unix_time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroString {
    source: String,
    parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Literal(String),
    Expansion(Expansion),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Expansion {
    letter: Letter,
    escapes_for_urls: bool,
    kept_parts: Option<usize>,
    is_reversed: bool,
    delimiters: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Letter {
    Sender,
    LocalPart,
    SenderDomain,
    Domain,
    ClientIp,
    ValidatedDomain,
    AddressFamily,
    HeloDomain,
    ReadableClientIp,
    ReceivingHost,
    Timestamp,
}

impl MacroContext {
    pub fn new(sender: &str, domain: &str, client_ip: IpAddr, helo_domain: &str) -> Self {
        let (local_part, sender_domain) = match sender.rsplit_once('@') {
            Some(("", domain)) => (DEFAULT_LOCAL_PART, domain),
            Some((local_part, domain)) => (local_part, domain),
            None => (DEFAULT_LOCAL_PART, sender),
        };
        Self {
            sender: format!("{local_part}@{sender_domain}"),
            local_part: local_part.to_owned(),
            sender_domain: sender_domain.to_owned(),
            domain: domain.to_owned(),
            client_ip: client_ip.to_canonical(),
            helo_domain: helo_domain.to_owned(),
            validated_domain: UNKNOWN.to_owned(),
            receiving_host: UNKNOWN.to_owned(),
            unix_time: 0,
        }
    }

    fn value_of(&self, letter: Letter) -> String {
        match letter {
            Letter::Sender => self.sender.clone(),
            Letter::LocalPart => self.local_part.clone(),
            Letter::SenderDomain => self.sender_domain.clone(),
            Letter::Domain => self.domain.clone(),
            Letter::ClientIp => dotted_address(self.client_ip),
            Letter::ValidatedDomain => self.validated_domain.clone(),
            Letter::AddressFamily => if self.client_ip.is_ipv4() { "in-addr" } else { "ip6" }.to_owned(),
            Letter::HeloDomain => self.helo_domain.clone(),
            Letter::ReadableClientIp => self.client_ip.to_string(),
            Letter::ReceivingHost => self.receiving_host.clone(),
            Letter::Timestamp => self.unix_time.to_string(),
        }
    }
}

impl MacroString {
    pub fn parse(text: &str, kind: MacroKind) -> Result<Self, SpfSyntaxError> {
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut ends_with_macro = false;
        let mut rest = text;
        while let Some((character, after)) = split_first(rest) {
            rest = after;
            ends_with_macro = character == '%';
            if !ends_with_macro {
                if !(character.is_ascii_graphic() || character == ' ' && kind == MacroKind::Explanation) {
                    let code = u32::from(character);
                    return Err(format!("illegal character U+{code:04X} in macro string").into());
                }

                literal.push(character);
                continue;
            }

            let (escape, after) = split_first(rest).ok_or("dangling % in macro string")?;
            rest = after;
            match escape {
                '%' => literal.push('%'),
                '_' => literal.push(' '),
                '-' => literal.push_str("%20"),
                '{' => {
                    let (expansion, after) = Expansion::parse(rest, kind)?;
                    rest = after;
                    if !literal.is_empty() {
                        parts.push(Part::Literal(take(&mut literal)));
                    }

                    parts.push(Part::Expansion(expansion));
                }
                _ => return Err(format!("invalid macro escape %{escape}").into()),
            }
        }

        if !literal.is_empty() {
            parts.push(Part::Literal(literal));
        }

        if kind == MacroKind::DomainSpec && text.is_empty() {
            return Err("empty domain-spec".into());
        }

        if kind == MacroKind::DomainSpec && !ends_with_macro && !ends_with_top_label(text) {
            return Err("domain-spec does not end in a top label".into());
        }

        Ok(Self { source: text.to_owned(), parts })
    }

    pub fn parse_domain_spec(text: &str) -> Result<Self, SpfSyntaxError> {
        Self::parse(text, MacroKind::DomainSpec)
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn uses_validated_domain(&self) -> bool {
        self.parts
            .iter()
            .any(|part| matches!(part, Part::Expansion(expansion) if expansion.letter == Letter::ValidatedDomain))
    }

    pub fn expand(&self, context: &MacroContext, max_length: usize) -> Option<String> {
        let mut text = String::new();
        for part in &self.parts {
            match part {
                Part::Literal(literal) => text.push_str(literal),
                Part::Expansion(expansion) => text.push_str(&expansion.expand(context)),
            }

            if text.len() > max_length {
                return None;
            }
        }

        Some(text)
    }

    pub fn expand_domain(&self, context: &MacroContext, max_length: usize) -> Option<String> {
        normalize_expanded(&self.expand(context, max_length)?)
    }
}

impl fmt::Display for MacroString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

impl Letter {
    fn parse(character: char) -> Option<Self> {
        Some(match character.to_ascii_lowercase() {
            's' => Self::Sender,
            'l' => Self::LocalPart,
            'o' => Self::SenderDomain,
            'd' => Self::Domain,
            'i' => Self::ClientIp,
            'p' => Self::ValidatedDomain,
            'v' => Self::AddressFamily,
            'h' => Self::HeloDomain,
            'c' => Self::ReadableClientIp,
            'r' => Self::ReceivingHost,
            't' => Self::Timestamp,
            _ => return None,
        })
    }

    fn is_for_explanations_only(self) -> bool {
        matches!(self, Self::ReadableClientIp | Self::ReceivingHost | Self::Timestamp)
    }
}

impl Expansion {
    fn parse(text: &str, kind: MacroKind) -> Result<(Self, &str), SpfSyntaxError> {
        let (character, rest) = split_first(text).ok_or("unterminated macro")?;
        let letter = Letter::parse(character).ok_or_else(|| format!("unknown macro letter {character}"))?;
        if letter.is_for_explanations_only() && kind != MacroKind::Explanation {
            return Err(format!("macro %{{{character}}} is only allowed in explanations").into());
        }

        let (digits, rest) = split_while(rest, |c| c.is_ascii_digit());
        let kept_parts = (!digits.is_empty()).then(|| digits.parse().unwrap_or(usize::MAX));
        if kept_parts == Some(0) {
            return Err("macro transformer digit count must not be zero".into());
        }

        let unreversed = rest.strip_prefix(['r', 'R']);
        let (delimiters, rest) = split_while(unreversed.unwrap_or(rest), |c| DELIMITERS.contains(c));
        let rest = rest.strip_prefix('}').ok_or("malformed macro")?;
        let expansion = Self {
            letter,
            escapes_for_urls: character.is_ascii_uppercase(),
            kept_parts,
            is_reversed: unreversed.is_some(),
            delimiters: if delimiters.is_empty() { DEFAULT_DELIMITER } else { delimiters }.to_owned(),
        };
        Ok((expansion, rest))
    }

    fn expand(&self, context: &MacroContext) -> String {
        let value = self.transform(context.value_of(self.letter));
        if self.escapes_for_urls { escape_for_urls(&value) } else { value }
    }

    fn transform(&self, value: String) -> String {
        if self.kept_parts.is_none() && !self.is_reversed && self.delimiters == DEFAULT_DELIMITER {
            return value;
        }

        let mut parts: Vec<&str> = value.split(|c| self.delimiters.contains(c)).collect();
        if self.is_reversed {
            parts.reverse();
        }

        let skipped = parts.len().saturating_sub(self.kept_parts.unwrap_or(usize::MAX));
        parts[skipped..].join(".")
    }
}

fn split_first(text: &str) -> Option<(char, &str)> {
    let mut characters = text.chars();
    characters.next().map(|first| (first, characters.as_str()))
}

fn split_while(text: &str, is_wanted: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(|c| !is_wanted(c)).unwrap_or(text.len()))
}

fn ends_with_top_label(text: &str) -> bool {
    let Some((_, label)) = text.strip_suffix('.').unwrap_or(text).rsplit_once('.') else {
        return false;
    };
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !label.bytes().all(|b| b.is_ascii_digit())
}

fn dotted_address(address: IpAddr) -> String {
    match address {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let nibbles = v6.octets().into_iter().flat_map(|octet| [octet >> 4, octet & 0xF]);
            nibbles.map(|nibble| format!("{nibble:x}")).collect::<Vec<String>>().join(".")
        }
    }
}

fn escape_for_urls(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            escaped.push_str(&format!("%{byte:02X}"));
        }
    }

    escaped
}
