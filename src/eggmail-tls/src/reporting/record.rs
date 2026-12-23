use std::fmt;

use eggmail_core::host_names;
use eggmail_core::https::HttpsUrl;
use eggmail_dns::{DnsResolver, lookups};

use super::tag_list;

pub const MAX_ENDPOINTS: usize = 8;

const VERSION: &str = "TLSRPTv1";
const MAX_RECORD_LENGTH: usize = 4096;
const MAX_ENDPOINT_LENGTH: usize = 2048;
const MAX_MAILBOX_LENGTH: usize = 254;
const MAX_LOCAL_PART_LENGTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportEndpoint {
    Mailbox(String),
    Https(HttpsUrl),
}

impl fmt::Display for ReportEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mailbox(address) => write!(f, "mailto:{address}"),
            Self::Https(url) => url.fmt(f),
        }
    }
}

pub async fn find_endpoints(dns: &dyn DnsResolver, domain: &str) -> Option<Vec<ReportEndpoint>> {
    let domain = host_names::normalize(domain)?;
    let texts = lookups::texts(dns, &format!("_smtp._tls.{domain}")).await.ok()?;
    select_endpoints(texts.iter().map(String::as_str))
}

pub fn select_endpoints<'a>(records: impl IntoIterator<Item = &'a str>) -> Option<Vec<ReportEndpoint>> {
    let mut candidates =
        records.into_iter().filter(|record| record.trim_start_matches([' ', '\t']).starts_with("v=TLSRPTv1"));
    let only = candidates.next()?;
    if candidates.next().is_some() { None } else { parse_endpoints(only) }
}

pub fn parse_endpoints(record: &str) -> Option<Vec<ReportEndpoint>> {
    if record.len() > MAX_RECORD_LENGTH {
        return None;
    }

    let mut fields = tag_list(record);
    let (name, version) = fields.next()??;
    if !name.eq_ignore_ascii_case("v") || version != VERSION {
        return None;
    }

    let mut endpoints = None;
    for field in fields {
        let (name, value) = field?;
        if name.eq_ignore_ascii_case("rua") {
            if endpoints.is_some() {
                return None;
            }

            let listed = value.split(',').filter_map(|uri| parse_endpoint(uri.trim_matches([' ', '\t'])));
            endpoints = Some(listed.take(MAX_ENDPOINTS).collect::<Vec<_>>());
        }
    }

    endpoints.filter(|endpoints| !endpoints.is_empty())
}

pub fn parse_endpoint(uri: &str) -> Option<ReportEndpoint> {
    if uri.len() > MAX_ENDPOINT_LENGTH {
        return None;
    }

    if uri.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:")) {
        let address = uri[7..].split('?').next()?;
        return is_mailbox(address).then(|| ReportEndpoint::Mailbox(address.to_owned()));
    }

    HttpsUrl::parse(uri).map(ReportEndpoint::Https)
}

fn is_mailbox(address: &str) -> bool {
    let is_plain = |c: char| !c.is_ascii_control() && !" <>,;\"\\".contains(c);
    address.len() <= MAX_MAILBOX_LENGTH
        && address.chars().all(is_plain)
        && address.split_once('@').is_some_and(|(local, domain)| {
            (1..=MAX_LOCAL_PART_LENGTH).contains(&local.len()) && host_names::normalize(domain).is_some()
        })
}
