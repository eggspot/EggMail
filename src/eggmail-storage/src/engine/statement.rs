use std::borrow::Cow;
use std::fmt::Write as _;

use super::Value;

#[derive(Debug, Clone)]
pub(crate) struct Statement<'a> {
    pub(crate) sql: Cow<'a, str>,
    pub(crate) parameters: Vec<Value<'a>>,
}

impl<'a> Statement<'a> {
    pub(crate) fn new(sql: impl Into<Cow<'a, str>>, parameters: impl Into<Vec<Value<'a>>>) -> Self {
        Self { sql: sql.into(), parameters: parameters.into() }
    }
}

pub(crate) struct Placeholders;

impl Placeholders {
    pub(crate) fn list(first: usize, count: usize) -> String {
        let numbers: Vec<String> = (first..first + count).map(|number| format!("${number}")).collect();
        numbers.join(", ")
    }

    pub(crate) fn rows(count: usize, width: usize) -> String {
        let rows: Vec<String> = (0..count).map(|row| format!("({})", Self::list(row * width + 1, width))).collect();
        rows.join(", ")
    }

    pub(crate) fn rounded(count: usize) -> usize {
        count.max(1).next_power_of_two()
    }
}

#[derive(Debug, Default)]
pub(crate) struct SqlBuilder<'a> {
    sql: String,
    parameters: Vec<Value<'a>>,
}

impl<'a> SqlBuilder<'a> {
    pub(crate) fn new(sql: impl Into<String>) -> Self {
        Self { sql: sql.into(), parameters: Vec::new() }
    }

    pub(crate) fn push(&mut self, sql: &str) -> &mut Self {
        self.sql.push_str(sql);
        self
    }

    pub(crate) fn bind(&mut self, value: impl Into<Value<'a>>) -> &mut Self {
        self.parameters.push(value.into());
        let _ = write!(self.sql, "${}", self.parameters.len());
        self
    }

    pub(crate) fn and(&mut self, condition: &str, value: impl Into<Value<'a>>) -> &mut Self {
        self.push(" AND ").push(condition).bind(value)
    }

    pub(crate) fn and_if(&mut self, condition: &str, value: Option<impl Into<Value<'a>>>) -> &mut Self {
        if let Some(value) = value {
            self.and(condition, value);
        }

        self
    }

    pub(crate) fn in_list<T: Into<Value<'a>> + Clone>(&mut self, items: &[T]) -> &mut Self {
        self.push("(");
        let count = if items.is_empty() { 0 } else { Placeholders::rounded(items.len()) };
        for position in 0..count {
            if position > 0 {
                self.push(", ");
            }

            self.bind(items[position.min(items.len() - 1)].clone());
        }

        if count == 0 {
            self.push("NULL");
        }

        self.push(")")
    }

    pub(crate) fn sql(&self) -> &str {
        &self.sql
    }

    pub(crate) fn parameters(&self) -> &[Value<'a>] {
        &self.parameters
    }

    pub(crate) fn build(self) -> Statement<'a> {
        Statement { sql: Cow::Owned(self.sql), parameters: self.parameters }
    }
}
