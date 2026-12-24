use std::net::IpAddr;

use crate::error::DnsError;
use crate::names;
use crate::records::{MxRecord, RecordData, RecordType, TlsaRecord};
use crate::resolver::DnsResolver;

pub async fn texts(dns: &dyn DnsResolver, name: &str) -> Result<Vec<String>, DnsError> {
    let response = dns.query(name, RecordType::TXT).await?;
    Ok(response.answers.iter().filter_map(|record| record.text()).map(str::to_owned).collect())
}

pub async fn mail_exchangers(dns: &dyn DnsResolver, name: &str) -> Result<Vec<MxRecord>, DnsError> {
    let response = dns.query(name, RecordType::MX).await?;
    let mut records: Vec<MxRecord> =
        response.answers.iter().filter_map(|record| record.mail_exchanger()).cloned().collect();
    records.sort_by_key(|record| record.preference);
    Ok(records)
}

pub async fn addresses(dns: &dyn DnsResolver, name: &str) -> Result<Vec<IpAddr>, DnsError> {
    let (v4, v6) = tokio::try_join!(dns.query(name, RecordType::A), dns.query(name, RecordType::AAAA))?;
    Ok(v4.answers.iter().chain(v6.answers.iter()).filter_map(|record| record.address()).collect())
}

pub async fn host_names(dns: &dyn DnsResolver, address: IpAddr) -> Result<Vec<String>, DnsError> {
    let response = dns.query(&names::reverse_lookup_name(address), RecordType::PTR).await?;
    let names = response.answers.iter().filter_map(|record| match &record.data {
        RecordData::Ptr(name) => Some(name.clone()),
        _ => None,
    });
    Ok(names.collect())
}

pub async fn tlsa_records(dns: &dyn DnsResolver, host: &str, port: u16) -> Result<Vec<TlsaRecord>, DnsError> {
    let Some(name) = names::tlsa_name(host, port) else {
        return Ok(Vec::new());
    };
    let response = dns.query(&name, RecordType::TLSA).await?;
    Ok(response.answers.iter().filter_map(|record| record.tlsa()).cloned().collect())
}
