use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DkimError {
    InvalidDomain,
    InvalidSelector,
    InvalidHeaderName(String),
    InvalidIdentity,
    InvalidLifetime,
    UnusableKey,
    TooManyHeaders,
    TooManySignedHeaders,
    MissingFrom,
    SigningFailed,
}

impl fmt::Display for DkimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDomain => f.write_str("the domain is not a valid ASCII domain name"),
            Self::InvalidSelector => f.write_str("the selector is not a valid DNS name"),
            Self::InvalidHeaderName(name) => write!(f, "'{name}' is not a valid header name to sign"),
            Self::InvalidIdentity => {
                f.write_str("the identity must be an address in the signing domain or one of its subdomains")
            }
            Self::InvalidLifetime => f.write_str("the signature lifetime must be at least one second"),
            Self::UnusableKey => f.write_str("the key is not an RSA private key of 2048 to 4096 bits"),
            Self::TooManyHeaders => f.write_str("the message has too many header fields to sign"),
            Self::TooManySignedHeaders => f.write_str("the message has too many instances of the signed headers"),
            Self::MissingFrom => f.write_str("the message has no From header, which DKIM requires to be signed"),
            Self::SigningFailed => f.write_str("the RSA signature could not be made"),
        }
    }
}

impl Error for DkimError {}
