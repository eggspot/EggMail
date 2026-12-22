use std::sync::Arc;

use eggmail_dns::{DnsResolver, RecordType};

use crate::dmarc::record::is_dmarc_record;
use crate::dmarc::report_uri::ReportUri;
use crate::public_suffixes::PublicSuffixList;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportAuthorization {
    Authorized,
    NotAuthorized,
    TemporaryError,
    NotApplicable,
}

pub struct ReportAuthorizer {
    dns: Arc<dyn DnsResolver>,
}

impl ReportAuthorizer {
    pub fn new(dns: Arc<dyn DnsResolver>) -> Self {
        Self { dns }
    }

    pub async fn check(&self, policy_domain: &str, uri: &ReportUri) -> ReportAuthorization {
        let Some(destination) = uri.mail_domain() else {
            return ReportAuthorization::NotApplicable;
        };
        if PublicSuffixList::bundled().have_same_organizational_domain(policy_domain, destination) {
            return ReportAuthorization::Authorized;
        }

        let name = authorization_record_name(policy_domain, destination);
        let response = self.dns.query(&name, RecordType::TXT).await.ok();
        let Some(response) = response.filter(|response| response.is_conclusive()) else {
            return ReportAuthorization::TemporaryError;
        };
        let mut records = response.answers.iter().filter_map(|record| record.text());
        if records.any(|text| is_dmarc_record(text) && permits(text, uri)) {
            ReportAuthorization::Authorized
        } else {
            ReportAuthorization::NotAuthorized
        }
    }

    pub async fn authorized_of(&self, policy_domain: &str, uris: &[ReportUri]) -> Vec<ReportUri> {
        let mut authorized = Vec::with_capacity(uris.len());
        for uri in uris {
            if self.check(policy_domain, uri).await == ReportAuthorization::Authorized {
                authorized.push(uri.clone());
            }
        }

        authorized
    }
}

pub fn authorization_record_name(policy_domain: &str, destination: &str) -> String {
    let plain = |domain: &str| domain.trim().trim_end_matches('.').to_ascii_lowercase();
    format!("{}._report._dmarc.{}", plain(policy_domain), plain(destination))
}

fn permits(authorization_record: &str, uri: &ReportUri) -> bool {
    let permitted_uris = authorization_record
        .split(';')
        .filter_map(|tag| tag.split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("rua"))
        .map(|(_, uris)| uris);
    permitted_uris.is_none_or(|uris| {
        uris.split(',').filter_map(ReportUri::parse).any(|permitted| is_same_mailbox(&permitted, uri))
    })
}

fn is_same_mailbox(first: &ReportUri, second: &ReportUri) -> bool {
    match (&first.mail_address, &second.mail_address) {
        (Some(first), Some(second)) => first.as_str().eq_ignore_ascii_case(second.as_str()),
        _ => false,
    }
}
