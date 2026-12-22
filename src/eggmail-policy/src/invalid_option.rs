use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidOption {
    reason: &'static str,
}

impl InvalidOption {
    pub(crate) fn unless(is_valid: bool, reason: &'static str) -> Result<(), Self> {
        if is_valid { Ok(()) } else { Err(Self { reason }) }
    }
}

impl fmt::Display for InvalidOption {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.reason)
    }
}

impl Error for InvalidOption {}
