pub(crate) const MAX_HEADER_BLOCK: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dialect {
    Sqlite,
    Postgres,
}

impl Dialect {
    pub(crate) fn lock_rows(self) -> &'static str {
        match self {
            Self::Sqlite => "",
            Self::Postgres => " FOR UPDATE",
        }
    }

    pub(crate) fn lock_free_rows(self) -> &'static str {
        match self {
            Self::Sqlite => "",
            Self::Postgres => " FOR UPDATE SKIP LOCKED",
        }
    }

    pub(crate) fn contains_ignoring_case(self, column: &str) -> String {
        match self {
            Self::Sqlite => format!("{column} LIKE "),
            Self::Postgres => format!("{column} ILIKE "),
        }
    }

    pub(crate) fn header_block_of(self, column: &str) -> String {
        let blank_line = match self {
            Self::Sqlite => format!("instr({column}, X'0D0A0D0A')"),
            Self::Postgres => format!("position('\\x0D0A0D0A'::bytea IN {column})"),
        };
        format!(
            "CASE WHEN {blank_line} BETWEEN 1 AND {MAX_HEADER_BLOCK} \
             THEN substr({column}, 1, {blank_line} + 3) END"
        )
    }

    pub(crate) fn largest_of(self, a: &str, b: &str) -> String {
        match self {
            Self::Sqlite => format!("max({a}, {b})"),
            Self::Postgres => format!("greatest({a}, {b})"),
        }
    }
}
