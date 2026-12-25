use std::collections::BTreeSet;
use std::fmt::Display;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_auth::public_suffixes::PublicSuffixList;
use eggmail_auth::spf::{SpfEvaluator, SpfOptions, SpfRequest, SpfStatus};
use eggmail_core::BoxFuture;
use eggmail_core::clock::Clock;
use eggmail_core::futures::join_all;
use eggmail_dkim::dns_record;
use eggmail_dkim::key_record::KeyRecord;
use eggmail_dns::names::reverse_lookup_name;
use eggmail_dns::{DnsError, DnsFailure, DnsRecord, DnsResolver, MxRecord, RecordData, RecordType, SrvRecord};
use eggmail_policy::verification_schedule::RecordsCheck;
use tokio::sync::Semaphore;
use tokio::time::timeout;

use super::names::lower_case_name;
use super::records::{ExpectedRecord, RecordPurpose, RecordValue};
use crate::settings::domains::without_prefix;

pub const MAX_PARALLEL_RECORDS: usize = 4;
const RECORD_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ALIASES: usize = 8;
const MAX_POLICY_ID_LENGTH: usize = 32;
const NOTHING_PROVEN: &str = "DNS lookup failed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordStatus {
    Pending,
    Correct,
    Missing,
    Invalid,
    Mismatch,
}

impl RecordStatus {
    pub const ALL: [Self; 5] = [Self::Pending, Self::Correct, Self::Missing, Self::Invalid, Self::Mismatch];

    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Correct => "ok",
            Self::Missing => "missing",
            Self::Invalid => "invalid",
            Self::Mismatch => "mismatch",
        }
    }

    pub fn named(name: &str) -> Self {
        Self::ALL.into_iter().find(|status| status.name() == name).unwrap_or(Self::Pending)
    }

    fn problem(self) -> Option<&'static str> {
        match self {
            Self::Pending | Self::Correct => None,
            Self::Missing => Some("is missing"),
            Self::Invalid => Some("is invalid"),
            Self::Mismatch => Some("does not have the expected value"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub status: RecordStatus,
    pub found: Option<String>,
}

impl Finding {
    pub(crate) const PENDING: Self = Self { status: RecordStatus::Pending, found: None };
    const MISSING: Self = Self { status: RecordStatus::Missing, found: None };

    fn new(status: RecordStatus, found: impl Into<String>) -> Self {
        Self { status, found: Some(found.into()) }
    }

    fn matching(is_match: bool, found: impl Into<String>) -> Self {
        Self::new(if is_match { RecordStatus::Correct } else { RecordStatus::Mismatch }, found)
    }

    fn valid(is_valid: bool, found: impl Into<String>) -> Self {
        Self::new(if is_valid { RecordStatus::Correct } else { RecordStatus::Invalid }, found)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedRecord {
    pub expected: ExpectedRecord,
    pub finding: Finding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainCheck {
    pub records: Vec<CheckedRecord>,
    pub outcome: RecordsCheck,
    pub problem: Option<String>,
}

#[derive(Clone)]
pub struct DomainChecker {
    dns: Arc<dyn DnsResolver>,
    clock: Arc<dyn Clock>,
    record_timeout: Duration,
}

impl DomainChecker {
    pub fn new(dns: Arc<dyn DnsResolver>, clock: Arc<dyn Clock>) -> Self {
        Self { dns, clock, record_timeout: RECORD_TIMEOUT }
    }

    pub fn with_record_timeout(self, record_timeout: Duration) -> Self {
        Self { record_timeout, ..self }
    }

    pub async fn check(&self, expected: &[ExpectedRecord]) -> DomainCheck {
        let slots = &Semaphore::new(MAX_PARALLEL_RECORDS);
        let checks = expected.iter().map(|record| -> BoxFuture<'_, CheckedRecord> {
            Box::pin(async move {
                let _slot = slots.acquire().await;
                let finding = timeout(self.record_timeout, self.look_up(record)).await;
                let finding = finding.ok().and_then(Result::ok).unwrap_or(Finding::PENDING);
                CheckedRecord { expected: record.clone(), finding }
            })
        });
        DomainCheck::of(join_all(checks).await)
    }

    async fn look_up(&self, record: &ExpectedRecord) -> Result<Finding, DnsError> {
        match (&record.value, record.purpose) {
            (RecordValue::Txt(wanted), RecordPurpose::Dkim | RecordPurpose::DkimSecond) => {
                self.look_up_dkim(&record.host, wanted).await
            }
            (RecordValue::Txt(wanted), RecordPurpose::Spf) => self.look_up_spf(&record.host, wanted).await,
            (RecordValue::Txt(_), RecordPurpose::Dmarc) => self.look_up_dmarc(&record.host).await,
            (RecordValue::Txt(_), RecordPurpose::TlsRpt) => self.look_up_tls_reporting(&record.host).await,
            (RecordValue::Txt(wanted), _) => self.look_up_mta_sts(&record.host, wanted).await,
            (RecordValue::Cname(target), RecordPurpose::MtaStsHost) => {
                self.look_up_policy_host(&record.host, target).await
            }
            (RecordValue::Cname(target), _) => {
                let aliases = self.aliases_of(&record.host).await?;
                let leads_there = aliases.contains(target);
                Ok(if aliases.is_empty() { Finding::MISSING } else { Finding::matching(leads_there, path(&aliases)) })
            }
            (RecordValue::Mx { host, .. }, purpose) => {
                self.look_up_mx(&record.host, host, purpose == RecordPurpose::InboundMx).await
            }
            (RecordValue::Srv { port, host }, _) => self.look_up_service(&record.host, *port, host).await,
            (RecordValue::Ptr(server), _) => self.look_up_reverse_dns(&record.host, server).await,
        }
    }

    async fn look_up_dkim(&self, host: &str, wanted: &str) -> Result<Finding, DnsError> {
        let texts = self.texts(host).await?;
        let wanted_key = dns_record::parse_value(wanted).ok().map(|key| key.public_key);
        let mut another_key = None;
        for text in &texts {
            let Ok(published) = KeyRecord::parse(text) else {
                continue;
            };
            if wanted_key.as_ref() == Some(&published.public_key) {
                return Ok(Finding::new(RecordStatus::Correct, text));
            }

            another_key = another_key.or(Some(text));
        }

        let no_key = texts.first().map(|text| Finding::new(RecordStatus::Invalid, text));
        let mismatch = another_key.map(|text| Finding::new(RecordStatus::Mismatch, text));
        Ok(mismatch.or(no_key).unwrap_or(Finding::MISSING))
    }

    async fn look_up_spf(&self, domain: &str, wanted: &str) -> Result<Finding, DnsError> {
        let records = self.texts_of_version(domain, "v=spf1").await?;
        let record = match records.as_slice() {
            [] => return Ok(Finding::MISSING),
            [record] => record,
            several => return Ok(Finding::new(RecordStatus::Invalid, several.join(" | "))),
        };
        let wanted: Vec<_> = spf_mechanisms(wanted).into_iter().filter(|mechanism| !is_all(mechanism)).collect();
        let senders = self.addresses_of_mechanisms(&wanted).await?;
        if senders.is_empty() {
            let published = spf_mechanisms(record);
            return Ok(Finding::matching(wanted.iter().all(|mechanism| published.contains(mechanism)), record));
        }

        let evaluator = SpfEvaluator::new(Arc::clone(&self.dns), Arc::clone(&self.clock), SpfOptions::default());
        let mut are_authorized = true;
        for sender in senders {
            let result = evaluator.check(&SpfRequest::for_helo(sender, domain)).await;
            if result.status == SpfStatus::TempError {
                return Err(DnsError::new(DnsFailure::Unspecified, "The SPF evaluation did not finish."));
            }

            are_authorized &= result.status == SpfStatus::Pass;
        }

        Ok(Finding::matching(are_authorized, record))
    }

    async fn addresses_of_mechanisms(&self, mechanisms: &[String]) -> Result<Vec<IpAddr>, DnsError> {
        let mut addresses = Vec::new();
        for mechanism in mechanisms {
            let mechanism = mechanism.trim_start_matches('+');
            if let Some(host) = mechanism.strip_prefix("a:") {
                addresses.extend(self.addresses(host).await?);
            } else if let Some(network) = mechanism.strip_prefix("ip4:").or_else(|| mechanism.strip_prefix("ip6:")) {
                addresses.extend(first_address(network));
            }
        }

        Ok(addresses)
    }

    async fn look_up_dmarc(&self, host: &str) -> Result<Finding, DnsError> {
        let mut records = self.texts_of_version(host, "v=DMARC1").await?;
        let mut origin = String::new();
        let domain = host.strip_prefix("_dmarc.").unwrap_or(host);
        let organization = PublicSuffixList::bundled().organizational_domain(domain);
        if records.is_empty() && organization != domain {
            let parent = format!("_dmarc.{organization}");
            records = self.texts_of_version(&parent, "v=DMARC1").await?;
            origin = format!("inherited from {parent}: ");
        }

        let is_policy = |policy: &str| ["none", "quarantine", "reject"].iter().any(|p| p.eq_ignore_ascii_case(policy));
        Ok(only_record(&records, |record| tag(record, "p").is_some_and(is_policy), &origin))
    }

    async fn look_up_tls_reporting(&self, host: &str) -> Result<Finding, DnsError> {
        let records = self.texts_of_version(host, "v=TLSRPTv1").await?;
        let is_address = |address: &str| {
            ["mailto:", "https://"].iter().any(|scheme| without_prefix(address.trim(), scheme).is_some())
        };
        Ok(only_record(&records, |record| tag(record, "rua").is_some_and(|rua| rua.split(',').all(is_address)), ""))
    }

    async fn look_up_mta_sts(&self, host: &str, wanted: &str) -> Result<Finding, DnsError> {
        let records = self.texts_of_version(host, "v=STSv1").await?;
        let is_id = |id: &&str| {
            (1..=MAX_POLICY_ID_LENGTH).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
        };
        let finding = only_record(&records, |record| tag(record, "id").filter(is_id).is_some(), "");
        let is_current = records.first().and_then(|record| tag(record, "id")) == tag(wanted, "id");
        let is_stale = finding.status == RecordStatus::Correct && !is_current;
        Ok(if is_stale { Finding { status: RecordStatus::Mismatch, ..finding } } else { finding })
    }

    async fn look_up_policy_host(&self, host: &str, server: &str) -> Result<Finding, DnsError> {
        let aliases = self.aliases_of(host).await?;
        if aliases.iter().any(|alias| alias == server) {
            return Ok(Finding::new(RecordStatus::Correct, path(&aliases)));
        }

        let own = self.addresses(aliases.last().map_or(host, String::as_str)).await?;
        if aliases.is_empty() && own.is_empty() {
            return Ok(Finding::MISSING);
        }

        let reaches_server = !own.is_disjoint(&self.addresses(server).await?);
        Ok(Finding::matching(reaches_server, if aliases.is_empty() { joined(&own) } else { path(&aliases) }))
    }

    async fn look_up_mx(&self, host: &str, server: &str, must_be_first: bool) -> Result<Finding, DnsError> {
        let answers = self.answers(host, RecordType::MX).await?;
        let mut exchangers: Vec<&MxRecord> = answers.iter().filter_map(DnsRecord::mail_exchanger).collect();
        exchangers.sort_by_key(|mx| mx.preference);
        let Some(first) = exchangers.first() else {
            return Ok(Finding::MISSING);
        };
        let is_usable = |mx: &&MxRecord| {
            lower_case_name(&mx.exchange) == server && (!must_be_first || mx.preference == first.preference)
        };
        let found = exchangers.iter().map(|mx| format!("{} {}", mx.preference, lower_case_name(&mx.exchange)));
        Ok(Finding::matching(exchangers.iter().any(is_usable), joined(found)))
    }

    async fn look_up_service(&self, host: &str, port: u16, server: &str) -> Result<Finding, DnsError> {
        let answers = self.answers(host, RecordType::SRV).await?;
        let mut services: Vec<&SrvRecord> = answers.iter().filter_map(DnsRecord::service).collect();
        services.sort_by_key(|service| service.priority);
        let Some(first) = services.first() else {
            return Ok(Finding::MISSING);
        };
        let is_this_server = |service: &&SrvRecord| {
            service.priority == first.priority && service.port == port && lower_case_name(&service.target) == server
        };
        let found = services.iter().map(|service| {
            format!("{} {} {} {}", service.priority, service.weight, service.port, lower_case_name(&service.target))
        });
        Ok(Finding::matching(services.iter().any(is_this_server), joined(found)))
    }

    async fn look_up_reverse_dns(&self, host: &str, server: &str) -> Result<Finding, DnsError> {
        let mut found: Vec<(Option<IpAddr>, String)> = Vec::new();
        if host.ends_with(".arpa") {
            found.extend(self.host_names(host).await?.into_iter().map(|name| (None, name)));
        } else {
            for address in self.addresses(server).await? {
                let names = self.host_names(&reverse_lookup_name(address)).await?;
                found.extend(names.into_iter().map(|name| (Some(address), name)));
            }
        }

        if found.is_empty() {
            return Ok(Finding::MISSING);
        }

        let is_match = found.iter().any(|(_, name)| name == server);
        let described = found.iter().map(|(address, name)| match address {
            Some(address) => format!("{address} -> {name}"),
            None => name.clone(),
        });
        Ok(Finding::matching(is_match, joined(described)))
    }

    async fn aliases_of(&self, host: &str) -> Result<Vec<String>, DnsError> {
        let mut aliases: Vec<String> = Vec::new();
        while aliases.len() < MAX_ALIASES {
            let current = aliases.last().map_or(host, String::as_str);
            let answers = self.answers(current, RecordType::CNAME).await?;
            let own = answers.iter().filter(|record| record.name.trim_end_matches('.').eq_ignore_ascii_case(current));
            match own.filter_map(DnsRecord::canonical_name).map(lower_case_name).next() {
                Some(target) if !aliases.contains(&target) => aliases.push(target),
                _ => break,
            }
        }

        Ok(aliases)
    }

    async fn host_names(&self, reverse_name: &str) -> Result<Vec<String>, DnsError> {
        let answers = self.answers(reverse_name, RecordType::PTR).await?;
        let names = answers.iter().filter_map(|record| match &record.data {
            RecordData::Ptr(name) => Some(lower_case_name(name)),
            _ => None,
        });
        Ok(names.collect())
    }

    async fn addresses(&self, host: &str) -> Result<BTreeSet<IpAddr>, DnsError> {
        let (v4, v6) = tokio::try_join!(self.answers(host, RecordType::A), self.answers(host, RecordType::AAAA))?;
        Ok(v4.iter().chain(v6.iter()).filter_map(DnsRecord::address).collect())
    }

    async fn texts_of_version(&self, host: &str, version: &str) -> Result<Vec<String>, DnsError> {
        let has_version = |text: &String| {
            text.trim().split([' ', ';', '\t']).next().is_some_and(|start| start.eq_ignore_ascii_case(version))
        };
        Ok(self.texts(host).await?.into_iter().filter(has_version).collect())
    }

    async fn texts(&self, host: &str) -> Result<Vec<String>, DnsError> {
        let answers = self.answers(host, RecordType::TXT).await?;
        Ok(answers.iter().filter_map(DnsRecord::text).map(str::to_owned).collect())
    }

    async fn answers(&self, host: &str, record_type: RecordType) -> Result<Arc<[DnsRecord]>, DnsError> {
        let response = self.dns.query(host, record_type).await?;
        if response.is_conclusive() {
            return Ok(response.answers);
        }

        Err(DnsError::new(DnsFailure::Unspecified, format!("The DNS server answered {}.", response.code)))
    }
}

impl DomainCheck {
    fn of(records: Vec<CheckedRecord>) -> Self {
        let required = || records.iter().filter(|record| record.expected.is_required);
        let problem = required().find_map(|CheckedRecord { expected, finding }| {
            let problem = finding.status.problem()?;
            Some(format!("{} record {} {problem}", expected.purpose.label(), expected.host))
        });
        let is_unknown = required().any(|record| record.finding.status == RecordStatus::Pending);
        let (outcome, problem) = match problem {
            Some(problem) => (RecordsCheck::NotCorrect, Some(problem)),
            None if is_unknown => (RecordsCheck::DnsTemporaryFailure, Some(NOTHING_PROVEN.to_owned())),
            None => (RecordsCheck::AllCorrect, None),
        };
        Self { records, outcome, problem }
    }
}

fn only_record(records: &[String], is_valid: impl Fn(&str) -> bool, origin: &str) -> Finding {
    match records {
        [] => Finding::MISSING,
        [record] => Finding::valid(is_valid(record), format!("{origin}{record}")),
        several => Finding::new(RecordStatus::Invalid, format!("{origin}{}", several.join(" | "))),
    }
}

fn spf_mechanisms(record: &str) -> Vec<String> {
    record.split_ascii_whitespace().skip(1).map(str::to_ascii_lowercase).collect()
}

fn is_all(mechanism: &str) -> bool {
    mechanism.trim_start_matches(['+', '-', '~', '?']) == "all"
}

fn first_address(network: &str) -> Option<IpAddr> {
    network.split('/').next()?.parse().ok()
}

fn tag<'r>(record: &'r str, name: &str) -> Option<&'r str> {
    let tags = record.split(';').filter_map(|part| part.split_once('='));
    let mut values = tags.filter(|(tag, _)| tag.trim().eq_ignore_ascii_case(name)).map(|(_, value)| value.trim());
    values.next()
}

fn path(aliases: &[String]) -> String {
    aliases.join(" -> ")
}

fn joined<T: Display>(items: impl IntoIterator<Item = T>) -> String {
    let items: Vec<_> = items.into_iter().map(|item| item.to_string()).collect();
    items.join(", ")
}
