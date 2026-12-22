use std::borrow::Cow;
use std::fmt::Write as _;
use std::net::IpAddr;

use idna::AsciiDenyList;
use idna::uts46::{DnsLength, Hyphens, Uts46};

use crate::wire::{MAX_LABEL_LENGTH, MAX_NAME_TEXT_LENGTH};

const MAX_INPUT_LENGTH: usize = 4 * 1024;

pub fn normalize(name: &str) -> Option<Cow<'_, str>> {
    if name.len() > MAX_INPUT_LENGTH {
        return None;
    }

    let name = name.strip_suffix('.').unwrap_or(name);
    let ascii = if name.is_ascii() { Cow::Borrowed(name) } else { to_punycode(name)? };
    if ascii.is_empty() {
        return Some(ascii);
    }

    if ascii.len() > MAX_NAME_TEXT_LENGTH || !ascii.split('.').all(is_valid_label) {
        return None;
    }

    if ascii.bytes().any(|b| b.is_ascii_uppercase()) { Some(ascii.to_ascii_lowercase().into()) } else { Some(ascii) }
}

fn to_punycode(name: &str) -> Option<Cow<'_, str>> {
    let ascii =
        Uts46::new().to_ascii(name.as_bytes(), AsciiDenyList::EMPTY, Hyphens::Allow, DnsLength::Ignore).ok()?;
    Some(match ascii.strip_suffix('.') {
        Some(without_dot) => Cow::Owned(without_dot.to_owned()),
        None => ascii,
    })
}

fn is_valid_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_LABEL_LENGTH && label.bytes().all(is_label_byte)
}

pub(crate) fn is_label_byte(byte: u8) -> bool {
    byte.is_ascii_graphic() && byte != b'\\'
}

pub fn is_valid(name: &str) -> bool {
    normalize(name).is_some()
}

pub fn is_same_or_below(name: &str, ancestor: &str) -> bool {
    let (Some(name), Some(ancestor)) = (normalize(name), normalize(ancestor)) else {
        return false;
    };
    ancestor.is_empty()
        || name.strip_suffix(&*ancestor).is_some_and(|below| below.is_empty() || below.ends_with('.'))
}

pub fn parent(name: &str) -> Option<String> {
    let name = normalize(name)?;
    if name.is_empty() {
        return None;
    }

    Some(name.split_once('.').map(|(_, parent)| parent.to_owned()).unwrap_or_default())
}

pub fn reverse_lookup_name(address: IpAddr) -> String {
    match address.to_canonical() {
        IpAddr::V4(_) => reversed_in_zone(address, "in-addr.arpa"),
        IpAddr::V6(_) => reversed_in_zone(address, "ip6.arpa"),
    }
}

pub fn reversed_in_zone(address: IpAddr, zone: &str) -> String {
    let mut name = String::with_capacity(64 + zone.len());
    match address.to_canonical() {
        IpAddr::V4(v4) => {
            let [a, b, c, d] = v4.octets();
            let _ = write!(name, "{d}.{c}.{b}.{a}");
        }
        IpAddr::V6(v6) => {
            for (index, byte) in v6.octets().iter().rev().enumerate() {
                let separator = if index == 0 { "" } else { "." };
                let _ = write!(name, "{separator}{:x}.{:x}", byte & 0xF, byte >> 4);
            }
        }
    }

    if !zone.is_empty() {
        name.push('.');
        name.push_str(zone);
    }

    name
}

pub fn tlsa_name(host: &str, port: u16) -> Option<String> {
    normalize(host).map(|host| format!("_{port}._tcp.{host}"))
}
