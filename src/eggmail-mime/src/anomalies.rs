use std::fmt;
use std::ops::{BitAnd, BitOr, BitOrAssign};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct MimeAnomalies(u64);

macro_rules! anomalies {
    ($($name:ident = $bit:literal,)*) => {
        impl MimeAnomalies {
            $(pub const $name: Self = Self(1 << $bit);)*

            const NAMES: &[(Self, &'static str)] = &[$((Self::$name, stringify!($name)),)*];
        }
    };
}

anomalies! {
    BARE_LF = 0,
    BARE_CR = 1,
    NUL_IN_HEADERS = 2,
    MISSING_COLON = 3,
    NON_ASCII_HEADERS = 4,
    HEADER_LINE_TOO_LONG = 5,
    TOO_MANY_HEADERS = 6,
    HEADER_BLOCK_TOO_LARGE = 7,
    NO_HEADER_BODY_SEPARATOR = 8,
    SPACE_BEFORE_COLON = 9,
    MISSING_BOUNDARY = 11,
    MISSING_CLOSE_DELIMITER = 12,
    MAX_DEPTH_EXCEEDED = 13,
    TOO_MANY_PARTS = 14,
    UNKNOWN_TRANSFER_ENCODING = 15,
    MALFORMED_BASE64 = 16,
    MALFORMED_QUOTED_PRINTABLE = 17,
    DECODED_SIZE_LIMIT = 18,
    UNKNOWN_CHARSET = 19,
    INVALID_CONTENT_TYPE = 20,
    BODY_LINE_TOO_LONG = 21,
    NUL_IN_BODY = 22,
    DUPLICATE_BOUNDARY = 23,
    TOO_MANY_PARAMETERS = 24,
    TOO_MANY_ADDRESSES = 25,
    INVALID_ENCODED_WORD = 26,
    INVALID_ADDRESS = 27,
    INVALID_DATE = 28,
    INVALID_PARAMETER_CONTINUATION = 29,
    NON_ASCII_BODY = 30,
}

impl MimeAnomalies {
    pub const NONE: Self = Self(0);

    pub const fn bits(self) -> u64 {
        self.0
    }

    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    pub const fn has_any(self, flags: Self) -> bool {
        self.0 & flags.0 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for MimeAnomalies {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitAnd for MimeAnomalies {
    type Output = Self;

    fn bitand(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

impl BitOrAssign for MimeAnomalies {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

impl fmt::Debug for MimeAnomalies {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = Self::NAMES.iter().filter(|(flag, _)| self.has_any(*flag)).map(|(_, name)| *name);
        f.debug_set().entries(names).finish()
    }
}
