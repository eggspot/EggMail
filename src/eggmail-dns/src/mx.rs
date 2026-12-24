use std::net::IpAddr;
use std::sync::Arc;

use aws_lc_rs::rand;
use eggmail_core::BoxFuture;
use eggmail_core::futures::join_all;
use eggmail_core::network_addresses::is_forbidden_mail_target;

use crate::names;
use crate::options::InvalidDnsOptions;
use crate::records::{MxRecord, RecordType, ResponseCode};
use crate::resolver::{DnsResolver, DnsResponse};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MxStatus {
    Resolved,
    NullMx,
    NoMailHost,
    TemporaryFailure,
    NonExistentDomain,
    AddressesRefused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AddressPreference {
    #[default]
    Ipv4First,
    Ipv6First,
    Ipv4Only,
    Ipv6Only,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailExchanger {
    pub host: String,
    pub preference: u16,
    pub addresses: Vec<IpAddr>,
    pub is_resolved_via_cname: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MxResolution {
    pub status: MxStatus,
    pub exchangers: Vec<MailExchanger>,
    pub is_implicit: bool,
    pub is_authenticated: bool,
    pub canonical_domain: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostAddresses {
    pub status: MxStatus,
    pub addresses: Vec<IpAddr>,
    pub is_resolved_via_cname: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MxResolverOptions {
    pub max_mx_hosts: usize,
    pub max_addresses_per_host: usize,
    pub address_preference: AddressPreference,
    pub allow_cname_exchanger: bool,
    pub exclude_special_addresses: bool,
}

impl Default for MxResolverOptions {
    fn default() -> Self {
        Self {
            max_mx_hosts: 10,
            max_addresses_per_host: 8,
            address_preference: AddressPreference::default(),
            allow_cname_exchanger: true,
            exclude_special_addresses: true,
        }
    }
}

pub type RandomBelow = Arc<dyn Fn(usize) -> usize + Send + Sync>;

#[derive(Clone)]
pub struct MxResolver {
    dns: Arc<dyn DnsResolver>,
    options: MxResolverOptions,
    random_below: RandomBelow,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChosenBy {
    Operator,
    RecipientDomain,
}

impl MxResolver {
    pub fn new(dns: Arc<dyn DnsResolver>, options: MxResolverOptions) -> Result<Self, InvalidDnsOptions> {
        Self::with_random(dns, options, Arc::new(random_below))
    }

    pub fn with_random(
        dns: Arc<dyn DnsResolver>,
        options: MxResolverOptions,
        random_below: RandomBelow,
    ) -> Result<Self, InvalidDnsOptions> {
        if options.max_mx_hosts == 0 || options.max_addresses_per_host == 0 {
            return Err(InvalidDnsOptions("at least one MX host and one address per host must be allowed"));
        }

        Ok(Self { dns, options, random_below })
    }

    pub async fn resolve(&self, domain: &str) -> MxResolution {
        let Some(name) = names::normalize(domain).filter(|name| !name.is_empty()) else {
            return failed(MxStatus::NonExistentDomain, format!("'{domain}' is not a valid domain name"));
        };
        let response = match self.dns.query(&name, RecordType::MX).await {
            Ok(response) => response,
            Err(error) => {
                return failed(MxStatus::TemporaryFailure, format!("MX lookup for {name} failed: {error}"));
            }
        };
        match response.code {
            ResponseCode::NO_ERROR => {}
            ResponseCode::NAME_ERROR => {
                return failed(MxStatus::NonExistentDomain, format!("domain {name} does not exist"));
            }
            code => return failed(MxStatus::TemporaryFailure, format!("MX lookup for {name} returned {code}")),
        }

        let published: Vec<&MxRecord> = response.answers.iter().filter_map(|record| record.mail_exchanger()).collect();
        if published.is_empty() {
            return described_by(&response, &name, self.resolve_implicit_mx(&name).await);
        }

        let records = self.in_order_of_preference(published);
        if records.is_empty() {
            let detail = format!("domain {name} publishes a null MX (RFC 7505) and does not accept mail");
            return failed(MxStatus::NullMx, detail);
        }

        let hosts = join_all(records.iter().map(|record| self.mail_host_addresses(&record.exchange))).await;
        let has_status = |status| hosts.iter().any(|host| host.status == status);
        let (is_temporary, is_refused) =
            (has_status(MxStatus::TemporaryFailure), has_status(MxStatus::AddressesRefused));
        let exchangers: Vec<MailExchanger> = records
            .iter()
            .zip(hosts)
            .filter(|(_, host)| host.status == MxStatus::Resolved)
            .map(|(record, host)| exchanger(&record.exchange, record.preference, host))
            .collect();
        if !exchangers.is_empty() {
            return described_by(&response, &name, resolved(exchangers));
        }

        if is_temporary {
            let detail = format!("no MX host of {name} could be resolved right now");
            return failed(MxStatus::TemporaryFailure, detail);
        }

        if is_refused {
            let detail = format!(
                "every MX host of {name} resolves only to addresses in a network the server may not deliver to"
            );
            return failed(MxStatus::AddressesRefused, detail);
        }

        failed(MxStatus::NoMailHost, format!("none of the MX hosts of {name} has an address"))
    }

    pub async fn resolve_host(&self, host: &str) -> HostAddresses {
        self.addresses_of(host, ChosenBy::Operator).await
    }

    async fn resolve_implicit_mx(&self, name: &str) -> MxResolution {
        let host = self.addresses_of(name, ChosenBy::RecipientDomain).await;
        match host.status {
            MxStatus::Resolved => MxResolution { is_implicit: true, ..resolved(vec![exchanger(name, 0, host)]) },
            MxStatus::TemporaryFailure => {
                let detail = format!("address lookup for {name} (implicit MX) failed temporarily");
                failed(MxStatus::TemporaryFailure, detail)
            }
            MxStatus::AddressesRefused => {
                let detail =
                    format!("the address of {name} (implicit MX) is in a network the server may not deliver to");
                failed(MxStatus::AddressesRefused, detail)
            }
            _ => {
                let detail = format!("domain {name} has no MX record and no usable address record");
                failed(MxStatus::NoMailHost, detail)
            }
        }
    }

    fn mail_host_addresses<'a>(&'a self, host: &'a str) -> BoxFuture<'a, HostAddresses> {
        Box::pin(self.addresses_of(host, ChosenBy::RecipientDomain))
    }

    async fn addresses_of(&self, host: &str, chosen_by: ChosenBy) -> HostAddresses {
        let Some(name) = names::normalize(host).filter(|name| !name.is_empty()) else {
            return no_addresses(MxStatus::NonExistentDomain, false);
        };
        let lookups = match self.options.address_preference {
            AddressPreference::Ipv4First => &[RecordType::A, RecordType::AAAA][..],
            AddressPreference::Ipv6First => &[RecordType::AAAA, RecordType::A],
            AddressPreference::Ipv4Only => &[RecordType::A],
            AddressPreference::Ipv6Only => &[RecordType::AAAA],
        };
        let responses = join_all(lookups.iter().map(|record_type| self.dns.query(&name, *record_type))).await;
        let conclusive: Vec<DnsResponse> = responses.into_iter().flatten().filter(DnsResponse::is_conclusive).collect();
        let is_temporary = conclusive.len() < lookups.len();
        let is_via_cname = conclusive
            .iter()
            .flat_map(|response| response.answers.iter())
            .any(|record| record.canonical_name().is_some());
        if is_via_cname && !self.options.allow_cname_exchanger {
            return no_addresses(MxStatus::NoMailHost, true);
        }

        let found = conclusive
            .iter()
            .filter(|response| response.is_success())
            .flat_map(|response| response.answers.iter())
            .filter_map(|record| record.address());
        let mut addresses = Vec::new();
        let mut is_refused = false;
        for address in found {
            if self.is_excluded(address, chosen_by) {
                is_refused = true;
            } else if addresses.len() < self.options.max_addresses_per_host && !addresses.contains(&address) {
                addresses.push(address);
            }
        }

        if !addresses.is_empty() {
            return HostAddresses { status: MxStatus::Resolved, addresses, is_resolved_via_cname: is_via_cname };
        }

        let status = if is_temporary {
            MxStatus::TemporaryFailure
        } else if is_refused {
            MxStatus::AddressesRefused
        } else if conclusive.iter().all(DnsResponse::is_missing_name) {
            MxStatus::NonExistentDomain
        } else {
            MxStatus::NoMailHost
        };
        no_addresses(status, is_via_cname)
    }

    fn is_excluded(&self, address: IpAddr, chosen_by: ChosenBy) -> bool {
        self.options.exclude_special_addresses
            && (is_special_address(address)
                || (chosen_by == ChosenBy::RecipientDomain && is_forbidden_mail_target(address)))
    }

    fn in_order_of_preference(&self, published: Vec<&MxRecord>) -> Vec<MxRecord> {
        let mut records: Vec<MxRecord> =
            published.into_iter().filter(|record| !record.exchange.is_empty()).cloned().collect();
        for last in (1..records.len()).rev() {
            records.swap(last, (self.random_below)(last + 1));
        }

        records.sort_by_key(|record| record.preference);
        records.truncate(self.options.max_mx_hosts);
        records
    }
}

pub fn is_special_address(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified() || v4.octets()[0] >= 224,
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.is_multicast(),
    }
}

fn random_below(limit: usize) -> usize {
    let mut bytes = [0; size_of::<usize>()];
    match rand::fill(&mut bytes) {
        Ok(()) => usize::from_ne_bytes(bytes) % limit,
        Err(_) => 0,
    }
}

fn exchanger(host: &str, preference: u16, found: HostAddresses) -> MailExchanger {
    MailExchanger {
        host: host.to_owned(),
        preference,
        addresses: found.addresses,
        is_resolved_via_cname: found.is_resolved_via_cname,
    }
}

fn described_by(mx_answer: &DnsResponse, domain: &str, resolution: MxResolution) -> MxResolution {
    MxResolution {
        is_authenticated: mx_answer.authenticated,
        canonical_domain: mx_answer.alias_target_of(domain).map(str::to_owned),
        ..resolution
    }
}

fn resolved(exchangers: Vec<MailExchanger>) -> MxResolution {
    MxResolution {
        status: MxStatus::Resolved,
        exchangers,
        is_implicit: false,
        is_authenticated: false,
        canonical_domain: None,
        detail: None,
    }
}

fn failed(status: MxStatus, detail: String) -> MxResolution {
    MxResolution { status, detail: Some(detail), ..resolved(Vec::new()) }
}

fn no_addresses(status: MxStatus, is_resolved_via_cname: bool) -> HostAddresses {
    HostAddresses { status, addresses: Vec::new(), is_resolved_via_cname }
}
