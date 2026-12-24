use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::spf::macros::{MacroKind, MacroString};
use crate::spf::result::SpfStatus;

const VERSION: &str = "v=spf1";
const MAX_IPV4_PREFIX: u32 = 32;
const MAX_IPV6_PREFIX: u32 = 128;
const MAX_REPORTED_NAME_LENGTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpfRecord {
    pub directives: Vec<Directive>,
    pub redirect: Option<MacroString>,
    pub explanation: Option<MacroString>,
    pub unknown_modifiers: Vec<UnknownModifier>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directive {
    pub status_on_match: SpfStatus,
    pub mechanism: Mechanism,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mechanism {
    All,
    Include(MacroString),
    A(Option<MacroString>, PrefixLengths),
    Mx(Option<MacroString>, PrefixLengths),
    Ptr(Option<MacroString>),
    Ip4(Ipv4Addr, u32),
    Ip6(Ipv6Addr, u32),
    Exists(MacroString),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefixLengths {
    pub ipv4: u32,
    pub ipv6: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownModifier {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpfSyntaxError(Cow<'static, str>);

pub fn is_spf_record(text: &str) -> bool {
    let has_version = text.get(..VERSION.len()).is_some_and(|version| version.eq_ignore_ascii_case(VERSION));
    has_version && matches!(text.as_bytes().get(VERSION.len()), None | Some(b' '))
}

impl SpfRecord {
    pub fn parse(text: &str, max_length: usize) -> Result<Self, SpfSyntaxError> {
        if !is_spf_record(text) {
            return Err("not an SPF version 1 record".into());
        }

        if text.len() > max_length {
            return Err("SPF record too long".into());
        }

        let mut record =
            Self { directives: Vec::new(), redirect: None, explanation: None, unknown_modifiers: Vec::new() };
        for term in text[VERSION.len()..].split(' ').filter(|term| !term.is_empty()) {
            match split_modifier(term) {
                Some((name, value)) => record.add_modifier(name, value)?,
                None => record.directives.push(Directive::parse(term)?),
            }
        }

        Ok(record)
    }

    pub fn has_all_mechanism(&self) -> bool {
        self.directives.iter().any(|directive| directive.mechanism == Mechanism::All)
    }

    fn add_modifier(&mut self, name: &str, value: &str) -> Result<(), SpfSyntaxError> {
        let known = if name.eq_ignore_ascii_case("redirect") {
            Some(("redirect", &mut self.redirect))
        } else if name.eq_ignore_ascii_case("exp") {
            Some(("exp", &mut self.explanation))
        } else {
            None
        };
        match known {
            Some((name, Some(_))) => return Err(format!("duplicate {name} modifier").into()),
            Some((name, domain)) => {
                *domain = Some(MacroString::parse_domain_spec(value).map_err(|error| error.within(name))?);
            }
            None => {
                MacroString::parse(value, MacroKind::ModifierValue)
                    .map_err(|error| error.within(&format!("modifier {name}")))?;
                self.unknown_modifiers.push(UnknownModifier { name: name.to_owned(), value: value.to_owned() });
            }
        }

        Ok(())
    }
}

impl Directive {
    fn parse(term: &str) -> Result<Self, SpfSyntaxError> {
        let qualifiers =
            [('+', SpfStatus::Pass), ('-', SpfStatus::Fail), ('~', SpfStatus::SoftFail), ('?', SpfStatus::Neutral)];
        let (status_on_match, text) = qualifiers
            .iter()
            .find_map(|(sign, status)| term.strip_prefix(*sign).map(|text| (*status, text)))
            .unwrap_or((SpfStatus::Pass, term));
        Ok(Self { status_on_match, mechanism: Mechanism::parse(text)?, text: text.to_owned() })
    }
}

impl Mechanism {
    fn parse(text: &str) -> Result<Self, SpfSyntaxError> {
        let (name, rest) = text.split_at(text.find([':', '/']).unwrap_or(text.len()));
        let argument = rest.strip_prefix(':');
        let name = name.to_ascii_lowercase();
        let parsed = match name.as_str() {
            "all" if rest.is_empty() => Ok(Self::All),
            "all" => Err("no argument is allowed".into()),
            "include" => required_domain(argument).map(Self::Include),
            "exists" => required_domain(argument).map(Self::Exists),
            "a" => domain_and_prefixes(rest).map(|(domain, prefixes)| Self::A(domain, prefixes)),
            "mx" => domain_and_prefixes(rest).map(|(domain, prefixes)| Self::Mx(domain, prefixes)),
            "ptr" if rest.is_empty() => Ok(Self::Ptr(None)),
            "ptr" => required_domain(argument).map(|domain| Self::Ptr(Some(domain))),
            "ip4" => network(argument, MAX_IPV4_PREFIX).map(|(address, prefix)| Self::Ip4(address, prefix)),
            "ip6" => network(argument, MAX_IPV6_PREFIX).map(|(address, prefix)| Self::Ip6(address, prefix)),
            _ => {
                let shown: String = name.chars().take(MAX_REPORTED_NAME_LENGTH).collect();
                return Err(format!("unknown mechanism '{shown}'").into());
            }
        };
        parsed.map_err(|error| error.within(&name))
    }
}

impl Default for PrefixLengths {
    fn default() -> Self {
        Self { ipv4: MAX_IPV4_PREFIX, ipv6: MAX_IPV6_PREFIX }
    }
}

impl PrefixLengths {
    fn parse(text: &str) -> Option<Self> {
        let mut prefixes = Self::default();
        if text.is_empty() {
            return Some(prefixes);
        }

        let lengths = text.strip_prefix('/')?;
        let (ipv4, ipv6) = match (lengths.strip_prefix('/'), lengths.split_once("//")) {
            (Some(ipv6), _) => (None, Some(ipv6)),
            (None, Some((ipv4, ipv6))) => (Some(ipv4), Some(ipv6)),
            (None, None) => (Some(lengths), None),
        };
        if let Some(ipv4) = ipv4 {
            prefixes.ipv4 = prefix_length(ipv4, MAX_IPV4_PREFIX)?;
        }

        if let Some(ipv6) = ipv6 {
            prefixes.ipv6 = prefix_length(ipv6, MAX_IPV6_PREFIX)?;
        }

        Some(prefixes)
    }

    pub fn contain(self, network: IpAddr, address: IpAddr) -> bool {
        match address {
            IpAddr::V4(_) => is_in_network(address, network, self.ipv4),
            IpAddr::V6(_) => is_in_network(address, network, self.ipv6),
        }
    }
}

pub(crate) fn is_in_network(address: IpAddr, network: IpAddr, prefix: u32) -> bool {
    match (address, network) {
        (IpAddr::V4(address), IpAddr::V4(network)) => {
            let difference = u32::from(address) ^ u32::from(network);
            difference.checked_shr(MAX_IPV4_PREFIX - prefix).unwrap_or(0) == 0
        }
        (IpAddr::V6(address), IpAddr::V6(network)) => {
            let difference = u128::from(address) ^ u128::from(network);
            difference.checked_shr(MAX_IPV6_PREFIX - prefix).unwrap_or(0) == 0
        }
        _ => false,
    }
}

fn split_modifier(term: &str) -> Option<(&str, &str)> {
    let (name, value) = term.split_once('=')?;
    let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    is_name.then_some((name, value))
}

fn required_domain(argument: Option<&str>) -> Result<MacroString, SpfSyntaxError> {
    let argument = argument.filter(|argument| !argument.is_empty()).ok_or("a domain-spec is required")?;
    MacroString::parse_domain_spec(argument)
}

fn domain_and_prefixes(rest: &str) -> Result<(Option<MacroString>, PrefixLengths), SpfSyntaxError> {
    let (domain, prefixes) = match rest.strip_prefix(':') {
        None => (None, rest),
        Some(argument) => {
            let (domain, prefixes) = argument.split_at(prefixes_start(argument));
            (Some(MacroString::parse_domain_spec(domain)?), prefixes)
        }
    };
    Ok((domain, PrefixLengths::parse(prefixes).ok_or("invalid CIDR length")?))
}

fn prefixes_start(argument: &str) -> usize {
    let mut is_in_macro = false;
    for (index, byte) in argument.bytes().enumerate() {
        match byte {
            b'{' => is_in_macro = true,
            b'}' => is_in_macro = false,
            b'/' if !is_in_macro => return index,
            _ => {}
        }
    }

    argument.len()
}

fn network<A: std::str::FromStr>(argument: Option<&str>, max_prefix: u32) -> Result<(A, u32), SpfSyntaxError> {
    let argument = argument.filter(|argument| !argument.is_empty()).ok_or("a network is required")?;
    let (address, prefix) = match argument.split_once('/') {
        None => (argument, max_prefix),
        Some((address, prefix)) => (address, prefix_length(prefix, max_prefix).ok_or("invalid CIDR length")?),
    };
    Ok((address.parse().map_err(|_| "invalid address")?, prefix))
}

fn prefix_length(text: &str, max: u32) -> Option<u32> {
    let is_plain_number = !text.is_empty()
        && text.len() <= 3
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text.len() == 1 || !text.starts_with('0'));
    if is_plain_number { text.parse().ok().filter(|length| *length <= max) } else { None }
}

impl SpfSyntaxError {
    fn within(self, place: &str) -> Self {
        Self(format!("{place}: {}", self.0).into())
    }
}

impl From<&'static str> for SpfSyntaxError {
    fn from(message: &'static str) -> Self {
        Self(message.into())
    }
}

impl From<String> for SpfSyntaxError {
    fn from(message: String) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for SpfSyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for SpfSyntaxError {}
