use std::io::{self, Write as _};
use std::net::IpAddr;

use flate2::Compression;
use flate2::write::GzEncoder;
use serde::Serialize;

use super::totals::{DomainTotals, FailureDetail, PolicyTotals};
use crate::failure::{PolicyType, TlsFailure};

pub const GZIP_MEDIA_TYPE: &str = "application/tlsrpt+gzip";

const LAST_SECOND_OF_DAY: i64 = 86_399;

#[derive(Debug, Clone)]
pub struct TlsReporter {
    pub organization: String,
    pub contact: String,
    pub submitter: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsReport {
    pub id: String,
    pub domain: String,
    pub file_name: String,
    pub compressed: Vec<u8>,
}

impl TlsReporter {
    pub fn report(&self, totals: &DomainTotals, id: &str) -> io::Result<TlsReport> {
        let json = serde_json::to_vec(&Report {
            organization_name: &self.organization,
            date_range: DateRange {
                start_datetime: format!("{}T00:00:00Z", totals.day),
                end_datetime: format!("{}T23:59:59Z", totals.day),
            },
            contact_info: &self.contact,
            report_id: id,
            policies: totals.policies.iter().map(|policy| PolicyResult::of(&totals.domain, policy)).collect(),
        })?;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&json)?;

        let begin = totals.day.midnight().assume_utc().unix_timestamp();
        let end = begin + LAST_SECOND_OF_DAY;
        let [submitter, domain, safe_id] = [&self.submitter, &totals.domain, id].map(file_name_part);
        Ok(TlsReport {
            id: id.to_owned(),
            domain: totals.domain.clone(),
            file_name: format!("{submitter}!{domain}!{begin}!{end}!{safe_id}.json.gz"),
            compressed: encoder.finish()?,
        })
    }
}

fn file_name_part(text: &str) -> String {
    text.replace(['!', '/', '\\'], "_")
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct Report<'a> {
    organization_name: &'a str,
    date_range: DateRange,
    contact_info: &'a str,
    report_id: &'a str,
    policies: Vec<PolicyResult<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct DateRange {
    start_datetime: String,
    end_datetime: String,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct PolicyResult<'a> {
    policy: PolicyDescription<'a>,
    summary: Summary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failure_details: Vec<Failure<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct PolicyDescription<'a> {
    policy_type: PolicyType,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    policy_string: &'a [String],
    policy_domain: &'a str,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    mx_host: &'a [String],
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct Summary {
    total_successful_session_count: u64,
    total_failure_session_count: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct Failure<'a> {
    result_type: TlsFailure,
    #[serde(skip_serializing_if = "Option::is_none")]
    sending_mta_ip: Option<IpAddr>,
    #[serde(skip_serializing_if = "str::is_empty")]
    receiving_mx_hostname: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    receiving_ip: Option<IpAddr>,
    failed_session_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    additional_information: Option<&'a str>,
}

impl<'a> PolicyResult<'a> {
    fn of(domain: &'a str, totals: &'a PolicyTotals) -> Self {
        Self {
            policy: PolicyDescription {
                policy_type: totals.policy.policy_type,
                policy_string: &totals.policy.lines,
                policy_domain: domain,
                mx_host: &totals.policy.mx_hosts,
            },
            summary: Summary {
                total_successful_session_count: totals.successes,
                total_failure_session_count: totals.failures,
            },
            failure_details: totals.failure_details.iter().map(Failure::of).collect(),
        }
    }
}

impl<'a> Failure<'a> {
    fn of(detail: &'a FailureDetail) -> Self {
        Self {
            result_type: detail.session.failure,
            sending_mta_ip: detail.session.sending_address,
            receiving_mx_hostname: &detail.session.mx_host,
            receiving_ip: detail.session.receiving_address,
            failed_session_count: detail.sessions,
            additional_information: detail.session.information.as_deref().filter(|text| !text.is_empty()),
        }
    }
}
