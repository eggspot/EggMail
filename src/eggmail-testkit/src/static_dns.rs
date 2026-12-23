use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use eggmail_core::BoxFuture;
use eggmail_dns::names::{self, reverse_lookup_name};
use eggmail_dns::{
    DnsError, DnsFailure, DnsRecord, DnsResolver, DnsResponse, MxRecord, RecordData, RecordType, ResponseCode, SrvRecord,
    TlsaRecord,
};

const TTL: u32 = 300;
const MAX_CNAME_DEPTH: usize = 8;

#[derive(Default)]
pub struct StaticDns {
    zone: Mutex<Zone>,
}

#[derive(Default)]
struct Zone {
    records: HashMap<String, Vec<DnsRecord>>,
    failures: HashMap<(String, RecordType), ResponseCode>,
    unanswered: HashSet<(String, RecordType)>,
    query_counts: HashMap<(String, RecordType), usize>,
    authenticated: bool,
    authenticated_names: HashSet<String>,
}

impl StaticDns {
    pub fn add(&self, name: &str, data: RecordData) -> &Self {
        self.add_with_ttl(name, TTL, data)
    }

    pub fn add_with_ttl(&self, name: &str, ttl: u32, data: RecordData) -> &Self {
        let name = plain(name);
        let record = DnsRecord { name: name.clone(), ttl, data };
        self.lock().records.entry(name).or_default().push(record);
        self
    }

    pub fn txt(&self, name: &str, text: &str) -> &Self {
        self.add(name, RecordData::Txt(text.to_owned()))
    }

    pub fn mx(&self, name: &str, preference: u16, exchange: &str) -> &Self {
        self.add(name, RecordData::Mx(MxRecord { preference, exchange: plain(exchange) }))
    }

    pub fn srv(&self, name: &str, priority: u16, port: u16, target: &str) -> &Self {
        self.add(name, RecordData::Srv(SrvRecord { priority, weight: 1, port, target: plain(target) }))
    }

    pub fn address(&self, name: &str, address: &str) -> &Self {
        match address.parse().expect("an IP address") {
            IpAddr::V4(v4) => self.add(name, RecordData::A(v4)),
            IpAddr::V6(v6) => self.add(name, RecordData::Aaaa(v6)),
        }
    }

    pub fn cname(&self, name: &str, target: &str) -> &Self {
        self.add(name, RecordData::Cname(plain(target)))
    }

    pub fn ns(&self, name: &str, server: &str) -> &Self {
        self.add(name, RecordData::Ns(plain(server)))
    }

    pub fn ptr(&self, address: &str, target: &str) -> &Self {
        let name = reverse_lookup_name(address.parse().expect("an IP address"));
        self.add(&name, RecordData::Ptr(plain(target)))
    }

    pub fn tlsa(&self, host: &str, port: u16, parameters: [u8; 3], data: &[u8]) -> &Self {
        let [usage, selector, matching_type] = parameters;
        let record = TlsaRecord { usage, selector, matching_type, data: data.to_vec() };
        self.add(&names::tlsa_name(host, port).expect("a host name"), RecordData::Tlsa(record))
    }

    pub fn fail(&self, name: &str, record_type: RecordType) -> &Self {
        self.fail_with(name, record_type, ResponseCode::SERVER_FAILURE)
    }

    pub fn fail_with(&self, name: &str, record_type: RecordType, code: ResponseCode) -> &Self {
        self.lock().failures.insert((plain(name), record_type), code);
        self
    }

    pub fn repair(&self, name: &str, record_type: RecordType) -> &Self {
        self.lock().failures.remove(&(plain(name), record_type));
        self
    }

    pub fn remove(&self, name: &str) -> &Self {
        self.lock().records.remove(&plain(name));
        self
    }

    pub fn set_authenticated(&self, authenticated: bool) -> &Self {
        self.lock().authenticated = authenticated;
        self
    }

    pub fn authenticate(&self, names: &[&str]) -> &Self {
        self.lock().authenticated_names.extend(names.iter().map(|name| plain(name)));
        self
    }

    pub fn leave_unanswered(&self, name: &str, record_type: RecordType) -> &Self {
        self.lock().unanswered.insert((plain(name), record_type));
        self
    }

    pub fn query_count(&self) -> usize {
        self.lock().query_counts.values().sum()
    }

    pub fn query_count_of(&self, name: &str, record_type: RecordType) -> usize {
        self.lock().query_counts.get(&(plain(name), record_type)).copied().unwrap_or(0)
    }

    fn lock(&self) -> MutexGuard<'_, Zone> {
        self.zone.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl DnsResolver for StaticDns {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        Box::pin(async move {
            let name = plain(name);
            let mut zone = self.lock();
            *zone.query_counts.entry((name.clone(), record_type)).or_default() += 1;
            if zone.unanswered.contains(&(name.clone(), record_type)) {
                return Err(DnsError::new(DnsFailure::Timeout, format!("no answer for {name}")));
            }

            Ok(zone.resolve(&name, record_type, 0))
        })
    }
}

impl Zone {
    fn resolve(&self, name: &str, record_type: RecordType, depth: usize) -> DnsResponse {
        if let Some(code) = self.failures.get(&(name.to_owned(), record_type)) {
            return DnsResponse::without_answers(*code);
        }

        let Some(records) = self.records.get(name) else {
            return DnsResponse { ttl: TTL, ..DnsResponse::without_answers(ResponseCode::NAME_ERROR) };
        };
        let is_wanted = |record: &&DnsRecord| {
            record_type == RecordType::ANY || record.data.record_type() == record_type
        };
        let answers: Vec<DnsRecord> = records.iter().filter(is_wanted).cloned().collect();
        let cname = records.iter().find_map(|record| record.canonical_name().map(|target| (record, target)));
        match cname {
            Some(_) if answers.is_empty() && depth >= MAX_CNAME_DEPTH => {
                DnsResponse::without_answers(ResponseCode::SERVER_FAILURE)
            }
            Some((record, target)) if answers.is_empty() => {
                let followed = self.resolve(target, record_type, depth + 1);
                let answers = [std::slice::from_ref(record), &followed.answers].concat();
                let authenticated = self.is_authenticated(name) && self.is_authenticated(target);
                response(followed.code, authenticated, answers, record.ttl.min(followed.ttl))
            }
            _ => {
                let ttl = answers.iter().map(|record| record.ttl).min().unwrap_or(TTL);
                response(ResponseCode::NO_ERROR, self.is_authenticated(name), answers, ttl)
            }
        }
    }

    fn is_authenticated(&self, name: &str) -> bool {
        self.authenticated || self.authenticated_names.contains(name)
    }
}

fn response(code: ResponseCode, authenticated: bool, answers: Vec<DnsRecord>, ttl: u32) -> DnsResponse {
    DnsResponse { code, authenticated, answers: answers.into(), ttl }
}

fn plain(name: &str) -> String {
    name.trim_end_matches('.').to_ascii_lowercase()
}
