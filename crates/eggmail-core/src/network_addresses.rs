use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddressClass {
    Public,
    Internal,
    Reserved,
    Documentation,
}

pub fn is_publicly_routable(address: IpAddr) -> bool {
    classify(address) == AddressClass::Public
}

pub fn is_internal_network(address: IpAddr) -> bool {
    classify(address) == AddressClass::Internal
}

pub fn is_forbidden_mail_target(address: IpAddr) -> bool {
    matches!(classify(address), AddressClass::Internal | AddressClass::Reserved)
}

fn classify(address: IpAddr) -> AddressClass {
    match address {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

fn classify_v4(address: Ipv4Addr) -> AddressClass {
    let [a, b, c, _] = address.octets();
    match (a, b, c) {
        (0 | 10 | 127, _, _)
        | (100, 64..=127, _)
        | (169, 254, _)
        | (172, 16..=31, _)
        | (192, 168, _)
        | (192, 0, 0) => AddressClass::Internal,
        (192, 0, 2) | (198, 51, 100) | (203, 0, 113) => AddressClass::Documentation,
        (192, 88, 99) | (198, 18 | 19, _) | (224.., _, _) => AddressClass::Reserved,
        _ => AddressClass::Public,
    }
}

fn classify_v6(address: Ipv6Addr) -> AddressClass {
    let segments = address.segments();
    let last_v4 = classify_v4(v4_from(segments[6], segments[7]));
    match segments {
        [0, 0, 0, 0, 0, 0xFFFF, _, _] | [0, 0, 0, 0, 0xFFFF, 0, _, _] | [0x64, 0xFF9B, 0, 0, 0, 0, _, _] => last_v4,
        [0, 0, 0, 0, 0, 0, _, _] if last_v4 == AddressClass::Internal => AddressClass::Internal,
        [0, 0, 0, 0, 0, 0, _, _] => AddressClass::Reserved,
        [0xFC00..=0xFDFF | 0xFE80..=0xFEFF, ..] => AddressClass::Internal,
        [0xFF00..=0xFFFF, ..] | [0x2001, 0, ..] | [0x100, 0, 0, 0, ..] | [0x64, 0xFF9B, 1, ..] => {
            AddressClass::Reserved
        }
        [0x2001, 0xDB8, ..] | [0x3FFF, 0..=0xFFF, ..] => AddressClass::Documentation,
        [0x2002, high, low, ..] => classify_v4(v4_from(high, low)),
        _ => AddressClass::Public,
    }
}

fn v4_from(high: u16, low: u16) -> Ipv4Addr {
    Ipv4Addr::from((u32::from(high) << 16) | u32::from(low))
}
