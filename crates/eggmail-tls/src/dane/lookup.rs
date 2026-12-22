use std::sync::Arc;

use eggmail_core::host_names;
use eggmail_dns::{DnsResolver, RecordType, ResponseCode, TlsaRecord};

use super::why_unusable;
use crate::failure::TlsFailure;

const MAX_ALIASES: usize = 8;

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

    pub async fn find(&self, mx_host: &str, port: u16, is_mx_authenticated: bool) -> DaneLookup {
        let Some(host) = host_names::normalize(mx_host) else {
            return DaneLookup::NotApplicable("MX host name is not a valid DNS name".to_owned());
        };
        if !is_mx_authenticated {
            return DaneLookup::NotApplicable(
                "MX records are not DNSSEC-authenticated; DANE does not apply (RFC 7672 section 2.2.1)".to_owned(),
            );
        }

        if let Some(target) = self.authenticated_alias_of(&host).await {
            let reference_names = vec![target.clone(), host.clone()];
            if let Some(found) = self.find_at(&target, port, reference_names).await {
                return found;
            }
        }

        let found = self.find_at(&host, port, vec![host.clone()]).await;
        found.unwrap_or_else(|| DaneLookup::NotApplicable(format!("no TLSA records for {host} port {port}")))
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
        if usable.is_empty() && ignored.is_empty() {
            return None;
        }

        if !response.authenticated {
            return Some(DaneLookup::NotApplicable(format!(
                "TLSA records at {name} are not DNSSEC-authenticated; ignored (RFC 7672 section 2.2)"
            )));
        }

        let is_usable = !usable.is_empty();
        let records = TlsaRecords { name, usable, ignored, reference_names };
        Some(if is_usable { DaneLookup::Usable(records) } else { DaneLookup::Unusable(records) })
    }

    async fn authenticated_alias_of(&self, host: &str) -> Option<String> {
        let response = self.dns.query(host, RecordType::A).await.ok()?;
        if !response.is_success() || !response.authenticated {
            return None;
        }

        let mut current = host.to_owned();
        for _ in 0..MAX_ALIASES {
            let mut aliases = response.answers.iter().filter(|record| record.name == current);
            let Some(target) = aliases.find_map(|record| record.canonical_name()) else {
                break;
            };
            current = host_names::normalize(target)?;
        }

        (current != host).then_some(current)
    }
}
