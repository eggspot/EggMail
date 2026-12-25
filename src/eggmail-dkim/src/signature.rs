use std::ops::Range;

use time::OffsetDateTime;

use crate::canonicalization::Canonicalization;
use crate::dns_record;
use crate::names::{identity_domain, is_identity_within, is_valid_domain, is_valid_selector};
use crate::result::{DkimFailure, DkimResult, Rejection};
use crate::tag_list::TagList;
use crate::tag_values::{base64, colon_list, decimal, has_whitespace, lowercase, quoted_printable, without_whitespace};

pub const MAX_SIGNED_HEADER_NAMES: usize = 512;
const MAX_TAGS: usize = 32;
const MAX_SIGNATURE_LENGTH: usize = 512;
const MAX_ALGORITHM_LENGTH: usize = 32;
const MAX_IDENTITY_LENGTH: usize = 512;
const BODY_HASH_LENGTH: usize = 32;
const SIGNATURE_PREFIX_LENGTH: usize = 8;
const SINGLE_TOKEN_TAGS: [&str; 9] = ["d", "s", "v", "a", "c", "q", "l", "t", "x"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureAlgorithm {
    Rsa,
    Ed25519,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub key_name: String,
    pub algorithm: SignatureAlgorithm,
    pub signature: Vec<u8>,
    pub signature_range: Range<usize>,
    pub body_hash: Vec<u8>,
    pub signed_headers: Vec<String>,
    pub header_canonicalization: Canonicalization,
    pub body_canonicalization: Canonicalization,
    pub body_length: Option<u64>,
    pub expiration: Option<u64>,
    pub is_identity_domain_exact: bool,
}

impl Signature {
    pub fn parse(
        field: &[u8],
        value_start: usize,
        max_length: usize,
        result: &mut DkimResult,
    ) -> Result<Self, Rejection> {
        if field.len() > max_length {
            return Err(Rejection::malformed("DKIM-Signature header too large"));
        }

        let tags = TagList::parse(field, value_start, MAX_TAGS)
            .map_err(|error| Rejection::malformed(format!("malformed signature: {error}")))?;
        if SINGLE_TOKEN_TAGS.iter().any(|name| tags.value(name).is_some_and(has_whitespace)) {
            return Err(Rejection::malformed("whitespace inside a single-token tag value"));
        }

        let domain = domain(&tags)?;
        result.domain = Some(domain.clone());
        let selector = selector(&tags)?;
        result.selector = Some(selector.clone());
        check_version(&tags)?;
        let algorithm = algorithm(&tags)?;
        result.algorithm = Some(algorithm.clone());
        let (signature, signature_range) = signature_value(&tags, result)?;
        let algorithm = SignatureAlgorithm::named(&algorithm)?;
        let body_hash = body_hash(&tags)?;
        let signed_headers = signed_headers(&tags)?;
        let (header_canonicalization, body_canonicalization) = canonicalizations(&tags)?;
        result.header_canonicalization = Some(header_canonicalization);
        result.body_canonicalization = Some(body_canonicalization);
        check_query_method(&tags)?;
        let body_length = number(&tags, "l")?;
        result.has_body_length_limit = body_length.is_some();
        result.signed_at = number(&tags, "t")?.and_then(time_of);
        let expiration = number(&tags, "x")?;
        result.expires_at = expiration.and_then(time_of);
        let identity = identity(&tags, &domain)?;
        let is_identity_domain_exact = identity
            .as_deref()
            .and_then(identity_domain)
            .is_none_or(|identity_domain| identity_domain.eq_ignore_ascii_case(&domain));
        result.identity = identity;
        Ok(Self {
            key_name: dns_record::name(&domain, &selector),
            algorithm,
            signature,
            signature_range,
            body_hash,
            signed_headers,
            header_canonicalization,
            body_canonicalization,
            body_length,
            expiration,
            is_identity_domain_exact,
        })
    }
}

fn required<'a>(tags: &TagList<'a>, name: &str) -> Result<&'a [u8], Rejection> {
    tags.filled_value(name).ok_or_else(|| Rejection::malformed(format!("missing {name}= tag")))
}

fn domain(tags: &TagList<'_>) -> Result<String, Rejection> {
    let domain = lowercase(required(tags, "d")?);
    if is_valid_domain(&domain) { Ok(domain) } else { Err(Rejection::malformed("invalid d= domain")) }
}

fn selector(tags: &TagList<'_>) -> Result<String, Rejection> {
    let selector = without_whitespace(required(tags, "s")?);
    if is_valid_selector(&selector) { Ok(selector) } else { Err(Rejection::malformed("invalid s= selector")) }
}

fn check_version(tags: &TagList<'_>) -> Result<(), Rejection> {
    match tags.value("v") {
        None => Err(Rejection::malformed("missing v= tag")),
        Some(b"1") => Ok(()),
        Some(_) => Err(Rejection::neutral(DkimFailure::UnsupportedVersion, "unsupported signature version")),
    }
}

fn algorithm(tags: &TagList<'_>) -> Result<String, Rejection> {
    let algorithm = lowercase(required(tags, "a")?);
    if algorithm.len() <= MAX_ALGORITHM_LENGTH { Ok(algorithm) } else { Err(unsupported("unsupported algorithm")) }
}

impl SignatureAlgorithm {
    fn named(name: &str) -> Result<Self, Rejection> {
        match name {
            "rsa-sha256" => Ok(Self::Rsa),
            "ed25519-sha256" => Ok(Self::Ed25519),
            "rsa-sha1" => {
                Err(Rejection::fail(DkimFailure::WeakAlgorithm, "rsa-sha1 signatures are not accepted (RFC 8301)"))
            }
            _ => Err(unsupported("unsupported algorithm")),
        }
    }
}

fn unsupported(reason: &'static str) -> Rejection {
    Rejection::neutral(DkimFailure::UnsupportedAlgorithm, reason)
}

fn signature_value(tags: &TagList<'_>, result: &mut DkimResult) -> Result<(Vec<u8>, Range<usize>), Rejection> {
    let tag =
        tags.find("b").filter(|tag| !tag.value.is_empty()).ok_or_else(|| Rejection::malformed("missing b= tag"))?;
    let signature = base64(tag.value, MAX_SIGNATURE_LENGTH).ok_or_else(|| Rejection::malformed("invalid b= value"))?;
    let mut prefix = without_whitespace(tag.value);
    prefix.truncate(SIGNATURE_PREFIX_LENGTH);
    result.signature_prefix = Some(prefix);
    Ok((signature, tag.untrimmed_value.clone()))
}

fn body_hash(tags: &TagList<'_>) -> Result<Vec<u8>, Rejection> {
    base64(required(tags, "bh")?, BODY_HASH_LENGTH)
        .filter(|hash| hash.len() == BODY_HASH_LENGTH)
        .ok_or_else(|| Rejection::malformed("invalid bh= value"))
}

fn signed_headers(tags: &TagList<'_>) -> Result<Vec<String>, Rejection> {
    let mut names = Vec::with_capacity(24);
    for name in colon_list(required(tags, "h")?) {
        if has_whitespace(name) {
            return Err(Rejection::malformed("invalid header name in h="));
        }

        if names.len() >= MAX_SIGNED_HEADER_NAMES {
            return Err(Rejection::malformed("too many header names in h="));
        }

        names.push(lowercase(name));
    }

    if names.is_empty() {
        return Err(Rejection::malformed("empty h= list"));
    }

    if !names.iter().any(|name| name == "from") {
        return Err(Rejection::neutral(DkimFailure::FromNotSigned, "From header is not covered by h="));
    }

    Ok(names)
}

fn canonicalizations(tags: &TagList<'_>) -> Result<(Canonicalization, Canonicalization), Rejection> {
    let Some(value) = tags.value("c") else {
        return Ok((Canonicalization::Simple, Canonicalization::Simple));
    };
    let value = lowercase(value);
    let (header, body) = value.split_once('/').unwrap_or((&value, "simple"));
    Canonicalization::parse(header)
        .zip(Canonicalization::parse(body))
        .ok_or_else(|| Rejection::malformed("invalid c= value"))
}

fn check_query_method(tags: &TagList<'_>) -> Result<(), Rejection> {
    if tags.value("q").is_none_or(|method| method.eq_ignore_ascii_case(b"dns/txt")) {
        Ok(())
    } else {
        Err(Rejection::neutral(DkimFailure::UnsupportedQueryMethod, "unsupported query method"))
    }
}

fn number(tags: &TagList<'_>, name: &str) -> Result<Option<u64>, Rejection> {
    let Some(value) = tags.value(name) else {
        return Ok(None);
    };
    decimal(value).map(Some).ok_or_else(|| Rejection::malformed(format!("invalid {name}= value")))
}

fn time_of(unix_seconds: u64) -> Option<OffsetDateTime> {
    i64::try_from(unix_seconds).ok().and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok())
}

fn identity(tags: &TagList<'_>, domain: &str) -> Result<Option<String>, Rejection> {
    let Some(value) = tags.value("i") else {
        return Ok(None);
    };
    Some(value)
        .filter(|value| value.len() <= MAX_IDENTITY_LENGTH)
        .and_then(quoted_printable)
        .filter(|identity| is_identity_within(identity, domain))
        .map(Some)
        .ok_or_else(|| Rejection::neutral(DkimFailure::InvalidIdentity, "i= is not within the d= domain"))
}
