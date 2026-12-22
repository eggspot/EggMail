use rustls::{CommonState, ProtocolVersion};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiatedTls {
    pub protocol: &'static str,
    pub cipher_suite: String,
}

impl NegotiatedTls {
    pub fn of(connection: &CommonState) -> Option<Self> {
        let protocol = match connection.protocol_version()? {
            ProtocolVersion::TLSv1_3 => "Tls13",
            ProtocolVersion::TLSv1_2 => "Tls12",
            _ => return None,
        };
        let cipher_suite = format!("{:?}", connection.negotiated_cipher_suite()?.suite());
        let cipher_suite = match cipher_suite.strip_prefix("TLS13_") {
            Some(name) => format!("TLS_{name}"),
            None => cipher_suite,
        };
        Some(Self { protocol, cipher_suite })
    }
}
