use std::sync::Arc;

use eggmail_core::host_names;
use eggmail_dns::{DnsResolver, RecordType, ResponseCode, TlsaRecord};

use super::why_unusable;
use crate::failure::TlsFailure;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsaRecords {
    pub name: String,
    pub usable: Vec<TlsaRecord>,
    pub ignored: Vec<TlsaRecord>,
    pub reference_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaneLookup {
    NotApplicable(String),
    Usable(TlsaRecords),
    Unusable(TlsaRecords),
    Failed { failure: TlsFailure, detail: String },
}

pub struct DaneLookups {
    dns: Arc<dyn DnsResolver>,
}

impl DaneLookups {
    pub fn new(dns: Arc<dyn DnsResolver>) -> Self {
        Self { dns }
    }

    pub async fn find(
        &self,
        mx_host: &str,
        port: u16,
        is_mx_authenticated: bool,
        next_hop_names: &[&str],
    ) -> DaneLookup {
        let Some(host) = host_names::normalize(mx_host) else {
            return DaneLookup::NotApplicable("MX host name is not a valid DNS name".to_owned());
        };
        if !is_mx_authenticated {
            return DaneLookup::NotApplicable(
                "MX records are not DNSSEC-authenticated; DANE does not apply (RFC 7672 section 2.2.1)".to_owned(),
            );
        }

        let Some(bases) = self.names_with_records(&host).await else {
            return DaneLookup::NotApplicable(format!(
                "the addresses of {host} are not DNSSEC-authenticated; DANE does not apply (RFC 7672 section 2.2.2)"
            ));
        };
        for base in &bases {
            let reference_names = distinct([base.as_str(), host.as_str()].iter().chain(next_hop_names));
            if let Some(found) = self.find_at(base, port, reference_names).await {
                return found;
            }
        }

        DaneLookup::NotApplicable(format!("no DNSSEC-authenticated TLSA records for {host} port {port}"))
    }

    async fn find_at(&self, base: &str, port: u16, reference_names: Vec<String>) -> Option<DaneLookup> {
        let name = format!("_{port}._tcp.{base}");
        let response = match self.dns.query(&name, RecordType::TLSA).await {
            Ok(response) => response,
            Err(error) => {
                let detail = format!("TLSA lookup for {name} failed: {error}");
                return Some(DaneLookup::Failed { failure: TlsFailure::ValidationFailure, detail });
            }
        };
        if !response.is_conclusive() {
            let failure = match response.code {
                ResponseCode::SERVER_FAILURE => TlsFailure::DnssecInvalid,
                _ => TlsFailure::ValidationFailure,
            };
            let detail = format!("TLSA lookup for {name} returned {}", response.code);
            return Some(DaneLookup::Failed { failure, detail });
        }

        let records = response.answers.iter().filter_map(|record| record.tlsa()).cloned();
        let (usable, ignored): (Vec<_>, Vec<_>) = records.partition(|record| why_unusable(record).is_none());
        if !response.authenticated || (usable.is_empty() && ignored.is_empty()) {
            return None;
        }

        let is_usable = !usable.is_empty();
        let records = TlsaRecords { name, usable, ignored, reference_names };
        Some(if is_usable { DaneLookup::Usable(records) } else { DaneLookup::Unusable(records) })
    }

    async fn names_with_records(&self, host: &str) -> Option<Vec<String>> {
        let addresses = match self.dns.query(host, RecordType::A).await {
            Ok(response) if response.is_conclusive() => response,
            _ => return Some(vec![host.to_owned()]),
        };
        let target = addresses.alias_target_of(host);
        if addresses.authenticated {
            return Some(target.and_then(host_names::normalize).into_iter().chain([host.to_owned()]).collect());
        }

        (target.is_some() && !self.is_unsigned_alias(host).await).then(|| vec![host.to_owned()])
    }

    async fn is_unsigned_alias(&self, host: &str) -> bool {
        let alias = self.dns.query(host, RecordType::CNAME).await;
        alias.is_ok_and(|response| response.is_conclusive() && !response.authenticated)
    }
}

fn distinct<'n>(names: impl Iterator<Item = &'n &'n str>) -> Vec<String> {
    let mut distinct: Vec<String> = Vec::new();
    for name in names {
        if !distinct.iter().any(|known| known == name) {
            distinct.push((*name).to_owned());
        }
    }

    distinct
}
