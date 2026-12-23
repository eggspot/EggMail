use std::collections::HashMap;
use std::net::IpAddr;

use eggmail_dns::wire::{self, HEADER_LENGTH};
use eggmail_dns::{RecordType, ResponseCode};

pub(crate) const RESPONSE_FLAGS: u16 = 0x8180;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Answer,
    Authority,
    Additional,
}

#[derive(Clone)]
enum Field {
    Bytes(Vec<u8>),
    Name(String),
}

#[derive(Clone)]
struct Record {
    section: Section,
    name: String,
    record_type: u16,
    class: u16,
    ttl: u32,
    data: Vec<Field>,
}

#[derive(Clone)]
pub(crate) struct Packet {
    pub id: u16,
    pub flags: u16,
    pub compress: bool,
    question: Option<Vec<u8>>,
    records: Vec<Record>,
}

impl Packet {
    pub(crate) fn response(id: u16, name: &str, record_type: RecordType) -> Self {
        let mut question = Writer::new(false);
        question.name(name);
        question.numbers(&[record_type.0, 1]);
        Self { id, flags: RESPONSE_FLAGS, compress: true, question: Some(question.bytes), records: Vec::new() }
    }

    pub(crate) fn reply_to(query: &[u8]) -> Self {
        let question = wire::question(query).expect("a question").to_vec();
        let id = u16::from_be_bytes([query[0], query[1]]);
        Self { id, flags: RESPONSE_FLAGS, compress: true, question: Some(question), records: Vec::new() }
    }

    pub(crate) fn code(mut self, code: ResponseCode) -> Self {
        self.flags = (self.flags & !0xF) | u16::from(code.0);
        self
    }

    pub(crate) fn without_question(mut self) -> Self {
        self.question = None;
        self
    }

    pub(crate) fn uncompressed(mut self) -> Self {
        self.compress = false;
        self
    }

    pub(crate) fn truncated(mut self) -> Self {
        self.flags |= wire::FLAG_TRUNCATED;
        self
    }

    pub(crate) fn authentic(mut self) -> Self {
        self.flags |= wire::FLAG_AUTHENTIC_DATA;
        self
    }

    pub(crate) fn ttl(mut self, ttl: u32) -> Self {
        self.records.last_mut().expect("a record").ttl = ttl;
        self
    }

    pub(crate) fn class(mut self, class: u16) -> Self {
        self.records.last_mut().expect("a record").class = class;
        self
    }

    pub(crate) fn in_additional_section(mut self) -> Self {
        self.records.last_mut().expect("a record").section = Section::Additional;
        self
    }

    pub(crate) fn raw(self, name: &str, record_type: u16, data: &[u8]) -> Self {
        self.record(Section::Answer, name, RecordType(record_type), vec![Field::Bytes(data.to_vec())])
    }

    pub(crate) fn address(self, name: &str, address: &str) -> Self {
        match address.parse().expect("an IP address") {
            IpAddr::V4(v4) => self.raw(name, RecordType::A.0, &v4.octets()),
            IpAddr::V6(v6) => self.raw(name, RecordType::AAAA.0, &v6.octets()),
        }
    }

    pub(crate) fn cname(self, name: &str, target: &str) -> Self {
        self.name_record(name, RecordType::CNAME, target)
    }

    pub(crate) fn ns(self, name: &str, target: &str) -> Self {
        self.name_record(name, RecordType::NS, target)
    }

    pub(crate) fn ptr(self, name: &str, target: &str) -> Self {
        self.name_record(name, RecordType::PTR, target)
    }

    pub(crate) fn mx(self, name: &str, preference: u16, exchange: &str) -> Self {
        let data = vec![Field::Bytes(preference.to_be_bytes().to_vec()), Field::Name(exchange.to_owned())];
        self.record(Section::Answer, name, RecordType::MX, data)
    }

    pub(crate) fn srv(self, name: &str, numbers: [u16; 3], target: &str) -> Self {
        let numbers = numbers.iter().flat_map(|number| number.to_be_bytes()).collect();
        let data = vec![Field::Bytes(numbers), Field::Name(target.to_owned())];
        self.record(Section::Answer, name, RecordType::SRV, data)
    }

    pub(crate) fn txt(self, name: &str, strings: &[&str]) -> Self {
        let mut data = Vec::new();
        for string in strings {
            data.push(u8::try_from(string.len()).expect("a short string"));
            data.extend_from_slice(string.as_bytes());
        }

        self.raw(name, RecordType::TXT.0, &data)
    }

    pub(crate) fn tlsa(self, name: &str, parameters: [u8; 3], data: &[u8]) -> Self {
        self.raw(name, RecordType::TLSA.0, &[&parameters, data].concat())
    }

    pub(crate) fn soa(self, name: &str, ttl: u32, minimum: u32) -> Self {
        self.start_of_authority(Section::Authority, name, minimum).ttl(ttl)
    }

    pub(crate) fn soa_answer(self, name: &str, minimum: u32) -> Self {
        self.start_of_authority(Section::Answer, name, minimum)
    }

    pub(crate) fn build(&self) -> Vec<u8> {
        let count = |section| {
            let records = self.records.iter().filter(|record| record.section == section).count();
            u16::try_from(records).expect("a small number of records")
        };
        let mut writer = Writer::new(self.compress);
        writer.numbers(&[
            self.id,
            self.flags,
            u16::from(self.question.is_some()),
            count(Section::Answer),
            count(Section::Authority),
            count(Section::Additional),
        ]);
        if let Some(question) = &self.question {
            writer.remember_question(question);
            writer.bytes.extend_from_slice(question);
        }

        for section in [Section::Answer, Section::Authority, Section::Additional] {
            self.records.iter().filter(|record| record.section == section).for_each(|record| writer.record(record));
        }

        writer.bytes
    }

    fn name_record(self, name: &str, record_type: RecordType, target: &str) -> Self {
        self.record(Section::Answer, name, record_type, vec![Field::Name(target.to_owned())])
    }

    fn start_of_authority(self, section: Section, name: &str, minimum: u32) -> Self {
        let numbers = [2_024_010_101, 7200, 900, 1_209_600, minimum];
        let data = vec![
            Field::Name("ns.example".to_owned()),
            Field::Name("hostmaster.example".to_owned()),
            Field::Bytes(numbers.iter().flat_map(|number: &u32| number.to_be_bytes()).collect()),
        ];
        self.record(section, name, RecordType::SOA, data)
    }

    fn record(mut self, section: Section, name: &str, record_type: RecordType, data: Vec<Field>) -> Self {
        self.records.push(Record {
            section,
            name: name.to_owned(),
            record_type: record_type.0,
            class: 1,
            ttl: 300,
            data,
        });
        self
    }
}

struct Writer {
    bytes: Vec<u8>,
    compress: bool,
    offsets: HashMap<String, usize>,
}

impl Writer {
    fn new(compress: bool) -> Self {
        Self { bytes: Vec::new(), compress, offsets: HashMap::new() }
    }

    fn numbers(&mut self, numbers: &[u16]) {
        self.bytes.extend(numbers.iter().flat_map(|number| number.to_be_bytes()));
    }

    fn remember_question(&mut self, question: &[u8]) {
        let mut labels = Vec::new();
        let mut position = 0;
        while question[position] != 0 {
            let end = position + 1 + usize::from(question[position]);
            let label = String::from_utf8_lossy(&question[position + 1..end]).to_ascii_lowercase();
            labels.push((HEADER_LENGTH + position, label));
            position = end;
        }

        for first in 0..labels.len() {
            let suffix: Vec<&str> = labels[first..].iter().map(|(_, label)| label.as_str()).collect();
            self.offsets.entry(suffix.join(".")).or_insert(labels[first].0);
        }
    }

    fn name(&mut self, name: &str) {
        let mut rest = name.trim_end_matches('.');
        while !rest.is_empty() {
            let suffix = rest.to_ascii_lowercase();
            if let Some(offset) = self.offsets.get(&suffix).filter(|_| self.compress) {
                let pointer = 0xC000 | u16::try_from(*offset).expect("a small offset");
                self.numbers(&[pointer]);
                return;
            }

            if self.bytes.len() < 0x3FFF {
                self.offsets.insert(suffix, self.bytes.len());
            }

            let (label, after) = rest.split_once('.').unwrap_or((rest, ""));
            self.bytes.push(u8::try_from(label.len()).expect("a short label"));
            self.bytes.extend_from_slice(label.as_bytes());
            rest = after;
        }

        self.bytes.push(0);
    }

    fn record(&mut self, record: &Record) {
        self.name(&record.name);
        self.numbers(&[record.record_type, record.class]);
        self.bytes.extend(record.ttl.to_be_bytes());
        let length_at = self.bytes.len();
        self.numbers(&[0]);
        for field in &record.data {
            match field {
                Field::Bytes(bytes) => self.bytes.extend_from_slice(bytes),
                Field::Name(name) => self.name(name),
            }
        }

        let length = u16::try_from(self.bytes.len() - length_at - 2).expect("a small record");
        self.bytes[length_at..length_at + 2].copy_from_slice(&length.to_be_bytes());
    }
}

pub(crate) fn from_hex(hex: &str) -> Vec<u8> {
    let digits: Vec<char> = hex.chars().filter(|c| !c.is_whitespace()).collect();
    let byte = |pair: &[char]| u8::from_str_radix(&pair.iter().collect::<String>(), 16).expect("a hex byte");
    digits.chunks(2).map(byte).collect()
}
