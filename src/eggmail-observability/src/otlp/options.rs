use std::time::Duration;

use eggmail_http_client::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OtlpTransport {
    #[default]
    Grpc,
    HttpProtobuf,
}

#[derive(Clone)]
pub struct OtlpOptions {
    pub endpoint: Url,
    pub transport: OtlpTransport,
    pub headers: Vec<(String, String)>,
    pub service_name: String,
    pub service_version: String,
    pub resource_attributes: Vec<(String, String)>,
    pub batch_interval: Duration,
    pub metrics_interval: Duration,
    pub request_timeout: Duration,
    pub stop_timeout: Duration,
}

impl OtlpOptions {
    pub fn new(endpoint: Url, transport: OtlpTransport) -> Self {
        Self {
            endpoint,
            transport,
            headers: Vec::new(),
            service_name: "eggmail".to_owned(),
            service_version: env!("CARGO_PKG_VERSION").to_owned(),
            resource_attributes: Vec::new(),
            batch_interval: Duration::from_secs(5),
            metrics_interval: Duration::from_secs(60),
            request_timeout: Duration::from_secs(10),
            stop_timeout: Duration::from_secs(5),
        }
    }
}

pub fn parse_pairs(text: &str) -> Vec<(String, String)> {
    let pairs = text.split(',').filter_map(|pair| pair.split_once('='));
    let decoded = pairs.map(|(name, value)| (percent_decoded(name.trim()), percent_decoded(value.trim())));
    decoded.filter(|(name, _)| !name.is_empty()).collect()
}

fn percent_decoded(text: &str) -> String {
    let mut decoded = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, following @ ..] = rest {
        let escaped = if *first == b'%' { following.first_chunk().and_then(byte_of) } else { None };
        rest = if escaped.is_some() { &following[2..] } else { following };
        decoded.push(escaped.unwrap_or(*first));
    }

    String::from_utf8(decoded).unwrap_or_else(|_| text.to_owned())
}

fn byte_of(digits: &[u8; 2]) -> Option<u8> {
    let [high, low] = digits.map(|digit| char::from(digit).to_digit(16));
    u8::try_from(high? * 16 + low?).ok()
}
