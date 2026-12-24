use std::error::Error;
use std::fmt;

use memchr::{memchr2, memchr3};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEndingViolation {
    BareLf,
    BareCr,
    Nul,
}

impl fmt::Display for LineEndingViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BareLf => "a line feed without a carriage return",
            Self::BareCr => "a carriage return without a line feed",
            Self::Nul => "a NUL byte",
        })
    }
}

impl Error for LineEndingViolation {}

#[derive(Debug, Clone)]
pub struct LineEndingCheck {
    rejects_nul: bool,
    is_after_cr: bool,
}

impl LineEndingCheck {
    pub fn new(rejects_nul: bool) -> Self {
        Self { rejects_nul, is_after_cr: false }
    }

    pub fn check(&mut self, data: &[u8]) -> Result<(), LineEndingViolation> {
        let mut rest = data;
        while let Some(first) = rest.first() {
            if self.is_after_cr {
                if *first != b'\n' {
                    return Err(LineEndingViolation::BareCr);
                }

                self.is_after_cr = false;
                rest = &rest[1..];
                continue;
            }

            let Some(position) = find_special(rest, self.rejects_nul) else {
                return Ok(());
            };
            match rest[position] {
                b'\r' => self.is_after_cr = true,
                b'\n' => return Err(LineEndingViolation::BareLf),
                _ => return Err(LineEndingViolation::Nul),
            }

            rest = &rest[position + 1..];
        }

        Ok(())
    }

    pub fn finish(&self) -> Result<(), LineEndingViolation> {
        if self.is_after_cr { Err(LineEndingViolation::BareCr) } else { Ok(()) }
    }
}

pub(crate) fn find_special(data: &[u8], finds_nul: bool) -> Option<usize> {
    if finds_nul { memchr3(b'\r', b'\n', 0, data) } else { memchr2(b'\r', b'\n', data) }
}
