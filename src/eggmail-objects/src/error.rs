use std::error::Error;
use std::fmt;

use eggmail_http_client::{HttpError, StatusCode};

#[derive(Debug)]
pub enum ObjectStorageError {
    InvalidAddress(String),
    Unreachable(HttpError),
    TimedOut,
    Busy(StatusCode),
    Refused { status: StatusCode, code: Option<String> },
    TooLarge { max_bytes: usize },
    UnreadableAnswer,
}

impl ObjectStorageError {
    pub fn is_temporary(&self) -> bool {
        matches!(self, Self::Unreachable(_) | Self::TimedOut | Self::Busy(_))
    }
}

impl fmt::Display for ObjectStorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress(problem) => f.write_str(problem),
            Self::Unreachable(error) => write!(f, "the object storage cannot be reached: {error}"),
            Self::TimedOut => f.write_str("the object storage did not answer in time"),
            Self::Busy(status) => write!(f, "the object storage is busy or failing (HTTP {})", status.as_u16()),
            Self::Refused { status, code: Some(code) } => {
                write!(f, "the object storage refused the request: {code} (HTTP {})", status.as_u16())
            }
            Self::Refused { status, code: None } => {
                write!(f, "the object storage refused the request (HTTP {})", status.as_u16())
            }
            Self::TooLarge { max_bytes } => write!(f, "the object is larger than {max_bytes} bytes"),
            Self::UnreadableAnswer => f.write_str("the answer of the object storage cannot be read"),
        }
    }
}

impl Error for ObjectStorageError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Unreachable(error) => Some(error),
            _ => None,
        }
    }
}
