use std::sync::Arc;

use eggmail_core::host_names;

use crate::dane::{DaneLookup, DaneLookups};
use crate::mta_sts::{MtaStsLookup, MtaStsPolicies};
use crate::policy::{TlsDecision, TlsLevel, TlsPreferences, decide};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainTlsPolicy {
    pub domain: String,
    pub preferences: TlsPreferences,
    pub mta_sts: MtaStsLookup,
}

#[derive(Default)]
pub struct OutboundTlsPolicies {
    mta_sts: Option<Arc<MtaStsPolicies>>,
    dane: Option<DaneLookups>,
}

impl OutboundTlsPolicies {
    pub fn new(mta_sts: Option<Arc<MtaStsPolicies>>, dane: Option<DaneLookups>) -> Self {
        Self { mta_sts, dane }
    }

    pub async fn for_domain(&self, recipient_domain: &str, preferences: TlsPreferences) -> DomainTlsPolicy {
        let Some(domain) = host_names::normalize(recipient_domain) else {
            let domain = recipient_domain.trim().trim_end_matches('.').to_ascii_lowercase();
            return DomainTlsPolicy { domain, preferences, mta_sts: MtaStsLookup::without_policy() };
        };
        let is_used = preferences.uses_mta_sts && preferences.level != TlsLevel::None;
        let mta_sts = match self.mta_sts.as_ref().filter(|_| is_used) {
            Some(policies) => policies.find(&domain).await,
            None => MtaStsLookup::without_policy(),
        };
        DomainTlsPolicy { domain, preferences, mta_sts }
    }

    pub async fn for_host(
        &self,
        domain: &DomainTlsPolicy,
        mx_host: &str,
        port: u16,
        is_mx_authenticated: bool,
        canonical_domain: Option<&str>,
    ) -> TlsDecision {
        let is_used = domain.preferences.uses_dane && domain.preferences.level != TlsLevel::None;
        let dane = match self.dane.as_ref().filter(|_| is_used) {
            Some(lookups) => {
                let next_hop_names: Vec<&str> =
                    [Some(domain.domain.as_str()), canonical_domain].into_iter().flatten().collect();
                lookups.find(mx_host, port, is_mx_authenticated, &next_hop_names).await
            }
            None => DaneLookup::NotApplicable("DANE is not used".to_owned()),
        };
        decide(&domain.domain, mx_host, &domain.preferences, &domain.mta_sts, dane)
    }
}
