pub mod accounts;
pub mod bodies;
pub mod company;
pub mod config;
pub mod history;
pub mod inbound;
pub mod mail;
pub mod maintenance;
pub mod messages;
pub mod replicas;
pub mod statistics;
mod stored_enum;
pub mod webhooks;

pub use accounts::*;
pub use bodies::*;
pub use company::*;
pub use config::*;
pub use history::*;
pub use inbound::*;
pub use mail::*;
pub use maintenance::*;
pub use messages::*;
pub use replicas::*;
pub use statistics::*;
pub use webhooks::*;

pub(crate) use stored_enum::stored_enum;

pub(crate) trait StoredEnum: Sized {
    fn of_stored(number: i64) -> Option<Self>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

impl<T> Page<T> {
    pub fn empty() -> Self {
        Self { items: Vec::new(), next_cursor: None }
    }

    pub(crate) fn of_rows(mut rows: Vec<T>, limit: usize, cursor_of: impl Fn(&T) -> String) -> Self {
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let next_cursor = if has_more { rows.last().map(cursor_of) } else { None };
        Self { items: rows, next_cursor }
    }
}
