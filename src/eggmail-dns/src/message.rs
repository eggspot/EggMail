use std::net::{Ipv4Addr, Ipv6Addr};

use crate::error::DnsError;
use crate::records::{
    DnsRecord, MxRecord, RecordData, RecordType, ResponseCode, SoaRecord, SrvRecord, TlsaRecord,
};
use crate::wire::{CLASS_IN, FLAG_AUTHENTIC_DATA, FLAG_TRUNCATED, HEADER_LENGTH, Header, MAX_NAME_WIRE_LENGTH};

const MAX_COMPRESSION_JUMPS: usize = 127;
const MIN_RECORD_LENGTH: usize = 11;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsMessage {
    pub header: Header,
    pub question: Option<Question>,
    pub answers: Vec<DnsRecord>,
    pub authority: Vec<DnsRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    pub record_type: RecordType,
}

impl DnsMessage {
    pub fn parse(packet: &[u8]) -> Result<Self, DnsError> {
        let header =
            Header::read(packet).ok_or_else(|| DnsError::malformed("message is shorter than the 12-byte header"))?;
        if header.question_count > 1 {
            return Err(DnsError::malformed("more than one question"));
        }

        let mut reader = Reader { packet, position: HEADER_LENGTH };
        let question = if header.question_count == 1 { Some(reader.question()?) } else { None };
        let answers = reader.section(header.answer_count)?;
        let authority = reader.section(header.authority_count)?;
        Ok(Self { header, question, answers, authority })
    }

    pub fn code(&self) -> ResponseCode {
        self.header.code()
    }

    pub fn is_truncated(&self) -> bool {
        self.header.has(FLAG_TRUNCATED)
    }

    pub fn has_authentic_data(&self) -> bool {
        self.header.has(FLAG_AUTHENTIC_DATA)
    }

    pub fn negative_ttl(&self) -> Option<u32> {
        self.authority.iter().find_map(|record| match &record.data {
            RecordData::Soa(soa) => Some(record.ttl.min(soa.minimum)),
            _ => None,
        })
    }
}

struct Reader<'a> {
    packet: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn question(&mut self) -> Result<Question, DnsError> {
        let name = self.name()?;
        let record_type = RecordType(self.u16()?);
        if self.u16()? != CLASS_IN {
            return Err(DnsError::malformed("question class is not IN"));
        }

        Ok(Question { name, record_type })
    }

    fn section(&mut self, count: u16) -> Result<Vec<DnsRecord>, DnsError> {
        let plausible = (self.packet.len() - self.position) / MIN_RECORD_LENGTH;
        let mut records = Vec::with_capacity(plausible.min(usize::from(count)));
        for _ in 0..count {
            records.extend(self.record()?);
        }

        Ok(records)
    }

    fn record(&mut self) -> Result<Option<DnsRecord>, DnsError> {
        let name = self.name()?;
        let record_type = RecordType(self.u16()?);
        let class = self.u16()?;
        let ttl = self.u32()?;
        let length = usize::from(self.u16()?);
        let start = self.position;
        let bytes = self.take(length)?;
        if class != CLASS_IN {
            return Ok(None);
        }

        let has_reserved_bit = ttl > i32::MAX as u32;
        let data = RecordReader { packet: self.packet, start, bytes }.data(record_type)?;
        Ok(Some(DnsRecord { name, ttl: if has_reserved_bit { 0 } else { ttl }, data }))
    }

    fn name(&mut self) -> Result<String, DnsError> {
        let (name, next) = read_name(self.packet, self.position)?;
        self.position = next;
        Ok(name)
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], DnsError> {
        let bytes = self.packet.get(self.position..self.position + length).ok_or_else(truncated)?;
        self.position += length;
        Ok(bytes)
    }

    fn u16(&mut self) -> Result<u16, DnsError> {
        self.take(2).map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, DnsError> {
        self.take(4).map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
}

struct RecordReader<'a> {
    packet: &'a [u8],
    start: usize,
    bytes: &'a [u8],
}

impl RecordReader<'_> {
    fn data(&self, record_type: RecordType) -> Result<RecordData, DnsError> {
        Ok(match record_type {
            RecordType::A => RecordData::A(Ipv4Addr::from(self.exactly::<4>("A record data is not 4 bytes")?)),
            RecordType::AAAA => {
                RecordData::Aaaa(Ipv6Addr::from(self.exactly::<16>("AAAA record data is not 16 bytes")?))
            }
            RecordType::CNAME => RecordData::Cname(self.last_name(0)?),
            RecordType::NS => RecordData::Ns(self.last_name(0)?),
            RecordType::PTR => RecordData::Ptr(self.last_name(0)?),
            RecordType::MX => match self.bytes {
                [high, low, _, ..] => RecordData::Mx(MxRecord {
                    preference: u16::from_be_bytes([*high, *low]),
                    exchange: self.last_name(2)?,
                }),
                _ => return Err(DnsError::malformed("MX record data is too short")),
            },
            RecordType::SRV => match self.bytes {
                [priority_high, priority_low, weight_high, weight_low, port_high, port_low, _, ..] => {
                    RecordData::Srv(SrvRecord {
                        priority: u16::from_be_bytes([*priority_high, *priority_low]),
                        weight: u16::from_be_bytes([*weight_high, *weight_low]),
                        port: u16::from_be_bytes([*port_high, *port_low]),
                        target: self.last_name(6)?,
                    })
                }
                _ => return Err(DnsError::malformed("SRV record data is too short")),
            },
            RecordType::TXT => RecordData::Txt(self.text()?),
            RecordType::SOA => RecordData::Soa(Box::new(self.start_of_authority()?)),
            RecordType::TLSA => match self.bytes {
                [usage, selector, matching_type, data @ ..] => RecordData::Tlsa(TlsaRecord {
                    usage: *usage,
                    selector: *selector,
                    matching_type: *matching_type,
                    data: data.to_vec(),
                }),
                _ => return Err(DnsError::malformed("TLSA record data is too short")),
            },
            _ => RecordData::Other(record_type, self.bytes.to_vec()),
        })
    }

    fn exactly<const N: usize>(&self, problem: &str) -> Result<[u8; N], DnsError> {
        self.bytes.try_into().map_err(|_| DnsError::malformed(problem))
    }

    fn end(&self) -> usize {
        self.start + self.bytes.len()
    }

    fn last_name(&self, offset: usize) -> Result<String, DnsError> {
        let (name, next) = read_name(self.packet, self.start + offset)?;
        if next == self.end() {
            Ok(name)
        } else {
            Err(DnsError::malformed("name does not fill the record data exactly"))
        }
    }

    fn text(&self) -> Result<String, DnsError> {
        let mut text = String::with_capacity(self.bytes.len());
        let mut rest = self.bytes;
        while let [length, after @ ..] = rest {
            let (string, next) = after
                .split_at_checked(usize::from(*length))
                .ok_or_else(|| DnsError::malformed("TXT character-string overruns the record data"))?;
            text.extend(string.iter().copied().map(char::from));
            rest = next;
        }

        Ok(text)
    }

    fn start_of_authority(&self) -> Result<SoaRecord, DnsError> {
        let (primary_server, next) = read_name(self.packet, self.start)?;
        let (responsible_mailbox, next) = read_name(self.packet, next)?;
        let numbers = self.packet.get(next..self.end()).unwrap_or_default();
        if numbers.len() != 20 {
            return Err(DnsError::malformed("SOA fixed fields are not 20 bytes"));
        }

        let number = |index: usize| {
            u32::from_be_bytes([
                numbers[index * 4],
                numbers[index * 4 + 1],
                numbers[index * 4 + 2],
                numbers[index * 4 + 3],
            ])
        };
        Ok(SoaRecord {
            primary_server,
            responsible_mailbox,
            serial: number(0),
            refresh: number(1),
            retry: number(2),
            expire: number(3),
            minimum: number(4),
        })
    }
}

fn read_name(packet: &[u8], offset: usize) -> Result<(String, usize), DnsError> {
    let mut name = String::new();
    let mut position = offset;
    let mut after_first_pointer = None;
    let mut jumps = 0;
    let mut wire_length = 1;
    loop {
        let length = usize::from(*packet.get(position).ok_or_else(truncated)?);
        match length {
            0 => return Ok((name, after_first_pointer.unwrap_or(position + 1))),
            0xC0.. => {
                let low = usize::from(*packet.get(position + 1).ok_or_else(truncated)?);
                let target = ((length & 0x3F) << 8) | low;
                after_first_pointer.get_or_insert(position + 2);
                if target >= position {
                    return Err(DnsError::malformed("compression pointer does not point backwards"));
                }

                jumps += 1;
                if jumps > MAX_COMPRESSION_JUMPS {
                    return Err(DnsError::malformed("too many compression pointers"));
                }

                position = target;
            }
            64.. => return Err(DnsError::malformed("reserved label type")),
            _ => {
                let label = packet.get(position + 1..position + 1 + length).ok_or_else(truncated)?;
                wire_length += length + 1;
                if wire_length > MAX_NAME_WIRE_LENGTH {
                    return Err(DnsError::malformed("name is longer than 255 bytes"));
                }

                if !name.is_empty() {
                    name.push('.');
                }

                label.iter().for_each(|byte| push_escaped(&mut name, *byte));
                position += 1 + length;
            }
        }
    }
}

fn push_escaped(name: &mut String, byte: u8) {
    match byte {
        b'.' | b'\\' => {
            name.push('\\');
            name.push(char::from(byte));
        }
        0x21..=0x7E => name.push(char::from(byte.to_ascii_lowercase())),
        _ => name.push_str(&format!("\\{byte:03}")),
    }
}

fn truncated() -> DnsError {
    DnsError::malformed("message is truncated")
}
