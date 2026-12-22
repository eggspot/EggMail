use std::error::Error;
use std::fmt;
use std::io;

use rustls::Error as RustlsError;

#[derive(Debug)]
pub enum HttpError {
    UnsupportedUrl,
    InvalidRequest,
    AddressRefused,
    ConnectFailed(io::Error),
    HandshakeFailed(io::Error),
    Broken(hyper::Error),
}

impl HttpError {
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::ConnectFailed(error) | Self::HandshakeFailed(error)
            if error.kind() == io::ErrorKind::TimedOut)
    }

    pub fn is_certificate_refused(&self) -> bool {
        let Self::HandshakeFailed(error) = self else {
            return false;
        };
        let cause = error.get_ref().and_then(|cause| cause.downcast_ref::<RustlsError>());
        matches!(cause, Some(RustlsError::InvalidCertificate(_)))
    }

    pub fn is_invalid_response(&self) -> bool {
        matches!(self, Self::Broken(error) if error.is_parse() || error.is_parse_too_large())
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedUrl => f.write_str("the URL is not an http or https URL with a host"),
            Self::InvalidRequest => f.write_str("the request cannot be written as HTTP"),
            Self::AddressRefused => f.write_str("the host has no address this server may connect to"),
            Self::ConnectFailed(error) => write!(f, "the connection failed: {error}"),
            Self::HandshakeFailed(error) => write!(f, "the TLS handshake failed: {error}"),
            Self::Broken(error) => write!(f, "the exchange failed: {error}"),
        }
    }
}

impl Error for HttpError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ConnectFailed(error) | Self::HandshakeFailed(error) => Some(error),
            Self::Broken(error) => Some(error),
            Self::UnsupportedUrl | Self::InvalidRequest | Self::AddressRefused => None,
        }
    }
}
