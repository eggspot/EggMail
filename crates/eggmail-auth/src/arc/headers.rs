use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::ops::Range;

use eggmail_dkim::header_fields::HeaderField;
use eggmail_dkim::names::{is_valid_domain, is_valid_selector};
use eggmail_dkim::signature::MAX_SIGNED_HEADER_NAMES;
use eggmail_dkim::tag_list::{Tag, TagList};
use eggmail_dkim::{Canonicalization, tag_values};
use time::OffsetDateTime;

use crate::arc::result::{ArcChainStatus, ArcFailure};
use crate::arc::{MAX_HEADER_LENGTH, MAX_INSTANCE};
use crate::authentication_results::AuthenticationResults;

const MAX_TAGS: usize = 24;
const MAX_SIGNATURE_LENGTH: usize = 1024;
const MAX_BODY_HASH_LENGTH: usize = 64;
const WHITESPACE: [char; 4] = [' ', '\t', '\r', '\n'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArcHeaderKind {
    Seal,
    MessageSignature,
    AuthenticationResults,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidArcHeader {
    pub failure: ArcFailure,
    pub reason: Cow<'static, str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcSeal {
    pub signing: SigningTags,
    pub chain_status: ArcChainStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcMessageSignature {
    pub signing: SigningTags,
    pub header_canonicalization: Canonicalization,
    pub body_canonicalization: Canonicalization,
    pub signed_headers: Vec<String>,
    pub body_hash: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcResults {
    pub instance: usize,
    pub body: String,
    pub results: Option<AuthenticationResults>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningTags {
    pub instance: usize,
    pub algorithm: String,
    pub domain: String,
    pub selector: String,
    pub signed_at: Option<OffsetDateTime>,
    pub signature: Vec<u8>,
    pub signature_range: Range<usize>,
}

type Parsed<T> = Result<T, InvalidArcHeader>;

impl ArcHeaderKind {
    pub const ALL: [Self; 3] = [Self::Seal, Self::MessageSignature, Self::AuthenticationResults];

    pub fn of(field: &HeaderField<'_>) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| field.is_named(kind.name()))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Seal => "ARC-Seal",
            Self::MessageSignature => "ARC-Message-Signature",
            Self::AuthenticationResults => "ARC-Authentication-Results",
        }
    }
}

impl ArcSeal {
    pub fn parse_value(value: &str) -> Parsed<Self> {
        Self::parse(value.as_bytes(), 0, MAX_HEADER_LENGTH)
    }

    pub(super) fn parse(field: &[u8], value_start: usize, max_length: usize) -> Parsed<Self> {
        let tags = read_tags(field, value_start, max_length)?;
        if tags.find("h").is_some() {
            return Err(malformed("h= is not allowed in an ARC-Seal"));
        }

        let signing = SigningTags::read(&tags)?;
        let chain_status = ArcChainStatus::parse(&required(&tags, "cv")?)
            .ok_or_else(|| malformed("invalid chain validation status (cv=)"))?;
        Ok(Self { signing, chain_status })
    }
}

impl ArcMessageSignature {
    pub fn parse_value(value: &str) -> Parsed<Self> {
        Self::parse(value.as_bytes(), 0, MAX_HEADER_LENGTH)
    }

    pub(super) fn parse(field: &[u8], value_start: usize, max_length: usize) -> Parsed<Self> {
        let tags = read_tags(field, value_start, max_length)?;
        if tags.find("l").is_some() {
            return Err(malformed("l= is not supported in an ARC-Message-Signature"));
        }

        let signing = SigningTags::read(&tags)?;
        let body_hash = binary(find(&tags, "bh")?, MAX_BODY_HASH_LENGTH)
            .ok_or_else(|| malformed("invalid body hash (bh=)"))?;
        let (header_canonicalization, body_canonicalization) = canonicalizations(&tags)?;
        let signed_headers = signed_headers(find(&tags, "h")?.value)?;
        Ok(Self { signing, header_canonicalization, body_canonicalization, signed_headers, body_hash })
    }
}

impl ArcResults {
    pub fn parse_value(value: &str) -> Parsed<Self> {
        Self::parse(value.as_bytes(), 0, MAX_HEADER_LENGTH)
    }

    pub(super) fn parse(field: &[u8], value_start: usize, max_length: usize) -> Parsed<Self> {
        check_length(field, max_length)?;
        let value = std::str::from_utf8(&field[value_start..]).map_err(|_| malformed("invalid UTF-8 in header"))?;
        let (tag, body) = value.split_once(';').ok_or_else(|| malformed("i= must be followed by ';'"))?;
        let number = tag
            .split_once('=')
            .filter(|(name, _)| name.trim_matches(WHITESPACE) == "i")
            .map(|(_, number)| number.trim_matches(WHITESPACE))
            .ok_or_else(|| malformed("missing i= tag"))?;
        let instance = instance_of(number.as_bytes())?;
        if body.chars().any(|c| c.is_ascii_control() && !WHITESPACE.contains(&c)) {
            return Err(malformed("control character in header"));
        }

        let unfolded = body.replace(['\r', '\n'], "");
        let body = unfolded.trim_matches(WHITESPACE).to_owned();
        if body.is_empty() {
            return Err(malformed("empty ARC-Authentication-Results body"));
        }

        let results = body.parse().ok();
        Ok(Self { instance, body, results })
    }
}

impl SigningTags {
    fn read(tags: &TagList<'_>) -> Parsed<Self> {
        let instance = instance_of(find(tags, "i")?.value)?;
        let algorithm = required(tags, "a")?.to_ascii_lowercase();
        let domain = required(tags, "d")?.trim_end_matches('.').to_ascii_lowercase();
        if !is_valid_domain(&domain) {
            return Err(malformed("invalid signing domain (d=)"));
        }

        let selector = required(tags, "s")?;
        if !is_valid_selector(&selector) {
            return Err(malformed("invalid selector (s=)"));
        }

        let signed_at = signing_time(tags)?;
        let signature_tag = find(tags, "b")?;
        let signature =
            binary(signature_tag, MAX_SIGNATURE_LENGTH).ok_or_else(|| malformed("invalid signature (b=)"))?;
        let signature_range = signature_tag.untrimmed_value.clone();
        Ok(Self { instance, algorithm, domain, selector, signed_at, signature, signature_range })
    }
}

pub(super) fn read_tags(field: &[u8], value_start: usize, max_length: usize) -> Parsed<TagList<'_>> {
    check_length(field, max_length)?;
    if has_empty_tag(&field[value_start..]) {
        return Err(malformed("empty tag"));
    }

    TagList::parse(field, value_start, MAX_TAGS).map_err(|error| malformed(error.to_string()))
}

pub(super) fn instance_of(value: &[u8]) -> Parsed<usize> {
    let number = number(value)
        .filter(|number| *number > 0)
        .ok_or_else(|| malformed("invalid instance number (i=)"))?;
    usize::try_from(number).ok().filter(|instance| *instance <= MAX_INSTANCE).ok_or_else(|| InvalidArcHeader {
        failure: ArcFailure::TooManyInstances,
        reason: format!("instance number above {MAX_INSTANCE}").into(),
    })
}

fn has_empty_tag(value: &[u8]) -> bool {
    let mut tags_before_last = value.rsplit(|b| *b == b';').skip(1);
    tags_before_last.any(|tag| tag.trim_ascii().is_empty())
}

fn check_length(field: &[u8], max_length: usize) -> Parsed<()> {
    if field.len() > max_length {
        Err(InvalidArcHeader { failure: ArcFailure::HeaderTooLong, reason: "header too long".into() })
    } else {
        Ok(())
    }
}

fn find<'t, 'a>(tags: &'t TagList<'a>, name: &str) -> Parsed<&'t Tag<'a>> {
    tags.find(name).ok_or_else(|| malformed(format!("missing {name}= tag")))
}

fn required(tags: &TagList<'_>, name: &str) -> Parsed<String> {
    let value = tags.filled_value(name).ok_or_else(|| malformed(format!("missing {name}= tag")))?;
    Ok(tag_values::without_whitespace(value))
}

fn number(value: &[u8]) -> Option<u64> {
    let has_leading_zero = value.len() > 1 && value.starts_with(b"0");
    tag_values::decimal(value).filter(|_| !has_leading_zero)
}

fn signing_time(tags: &TagList<'_>) -> Parsed<Option<OffsetDateTime>> {
    let Some(value) = tags.value("t") else {
        return Ok(None);
    };
    let seconds = number(value).ok_or_else(|| malformed("invalid timestamp (t=)"))?;
    Ok(i64::try_from(seconds).ok().and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok()))
}

fn binary(tag: &Tag<'_>, max_length: usize) -> Option<Vec<u8>> {
    tag_values::base64(tag.value, max_length).filter(|decoded| !decoded.is_empty())
}

fn canonicalizations(tags: &TagList<'_>) -> Parsed<(Canonicalization, Canonicalization)> {
    let Some(value) = tags.value("c") else {
        return Ok((Canonicalization::Simple, Canonicalization::Simple));
    };
    let value = tag_values::lowercase(value);
    let (header, body) = value.split_once('/').unwrap_or((&value, "simple"));
    Canonicalization::parse(header)
        .zip(Canonicalization::parse(body))
        .ok_or_else(|| malformed("invalid canonicalization (c=)"))
}

fn signed_headers(value: &[u8]) -> Parsed<Vec<String>> {
    let names: Vec<&[u8]> = value.split(|b| *b == b':').map(<[u8]>::trim_ascii).collect();
    if names.len() > MAX_SIGNED_HEADER_NAMES {
        return Err(malformed("too many header names in h="));
    }

    names.into_iter().map(signed_header).collect()
}

fn signed_header(name: &[u8]) -> Parsed<String> {
    if name.is_empty() || tag_values::has_whitespace(name) {
        return Err(malformed("empty or invalid header name in h="));
    }

    let name = tag_values::lowercase(name);
    if matches!(name.as_str(), "arc-seal" | "arc-message-signature") {
        return Err(malformed("h= must not list ARC-Seal or ARC-Message-Signature"));
    }

    Ok(name)
}

fn malformed(reason: impl Into<Cow<'static, str>>) -> InvalidArcHeader {
    InvalidArcHeader { failure: ArcFailure::MalformedHeader, reason: reason.into() }
}

impl fmt::Display for InvalidArcHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl Error for InvalidArcHeader {}
