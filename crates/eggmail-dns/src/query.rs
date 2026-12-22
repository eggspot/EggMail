use crate::error::{DnsError, DnsFailure};
use crate::names::is_label_byte;
use crate::records::RecordType;
use crate::wire::{
    CLASS_IN, FLAG_AUTHENTIC_DATA, FLAG_CHECKING_DISABLED, FLAG_RECURSION_DESIRED, HEADER_LENGTH, MAX_LABEL_LENGTH,
    MAX_NAME_TEXT_LENGTH, MAX_NAME_WIRE_LENGTH,
};

pub const DEFAULT_UDP_PAYLOAD_SIZE: u16 = 1232;
pub const MIN_UDP_PAYLOAD_SIZE: u16 = 512;
const EDNS_RECORD_LENGTH: usize = 11;
const DNSSEC_OK: u16 = 0x8000;
pub const MAX_QUERY_LENGTH: usize = HEADER_LENGTH + MAX_NAME_WIRE_LENGTH + 4 + EDNS_RECORD_LENGTH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryOptions {
    pub edns_udp_payload_size: Option<u16>,
    pub dnssec_ok: bool,
    pub authentic_data: bool,
    pub checking_disabled: bool,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            edns_udp_payload_size: Some(DEFAULT_UDP_PAYLOAD_SIZE),
            dnssec_ok: false,
            authentic_data: false,
            checking_disabled: false,
        }
    }
}

pub fn build_query(
    id: u16,
    name: &str,
    record_type: RecordType,
    options: &QueryOptions,
) -> Result<Vec<u8>, DnsError> {
    let mut flags = FLAG_RECURSION_DESIRED;
    if options.authentic_data {
        flags |= FLAG_AUTHENTIC_DATA;
    }

    if options.checking_disabled {
        flags |= FLAG_CHECKING_DISABLED;
    }

    let mut query = Vec::with_capacity(MAX_QUERY_LENGTH);
    let additional_count = u16::from(options.edns_udp_payload_size.is_some());
    push_all(&mut query, &[id, flags, 1, 0, 0, additional_count]);
    push_name(&mut query, name)?;
    push_all(&mut query, &[record_type.0, CLASS_IN]);
    if let Some(size) = options.edns_udp_payload_size {
        let extended_flags = if options.dnssec_ok { DNSSEC_OK } else { 0 };
        query.push(0);
        push_all(&mut query, &[RecordType::OPT.0, size.max(MIN_UDP_PAYLOAD_SIZE), 0, extended_flags, 0]);
    }

    Ok(query)
}

fn push_all(query: &mut Vec<u8>, numbers: &[u16]) {
    query.extend(numbers.iter().flat_map(|number| number.to_be_bytes()));
}

fn push_name(query: &mut Vec<u8>, name: &str) -> Result<(), DnsError> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.len() > MAX_NAME_TEXT_LENGTH {
        return Err(invalid("name is too long"));
    }

    if !name.is_empty() {
        for label in name.split('.') {
            push_label(query, label.as_bytes())?;
        }
    }

    query.push(0);
    Ok(())
}

fn push_label(query: &mut Vec<u8>, label: &[u8]) -> Result<(), DnsError> {
    if label.is_empty() {
        return Err(invalid("empty label"));
    }

    if !label.iter().copied().all(is_label_byte) {
        return Err(invalid("name contains a character that is not allowed on the wire"));
    }

    let length = u8::try_from(label.len()).ok().filter(|length| usize::from(*length) <= MAX_LABEL_LENGTH);
    query.push(length.ok_or_else(|| invalid("label is longer than 63 bytes"))?);
    query.extend_from_slice(label);
    Ok(())
}

fn invalid(reason: &str) -> DnsError {
    DnsError::new(DnsFailure::InvalidRequest, format!("Cannot encode DNS query: {reason}."))
}
