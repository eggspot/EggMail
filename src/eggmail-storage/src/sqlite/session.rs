use rusqlite::Connection;

use crate::engine::{Row, Statement, Value};
use crate::error::{Result, StorageError};

const CACHED_STATEMENTS: usize = 256;

pub(crate) struct SqliteSession {
    connection: Connection,
}

impl SqliteSession {
    pub(crate) fn new(connection: Connection) -> Self {
        connection.set_prepared_statement_cache_capacity(CACHED_STATEMENTS);
        Self { connection }
    }

    pub(crate) fn execute(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<u64> {
        let mut statement = self.connection.prepare_cached(sql)?;
        bind(&mut statement, parameters)?;
        Ok(statement.raw_execute()? as u64)
    }

    pub(crate) fn query(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<Vec<Row>> {
        let mut statement = self.connection.prepare_cached(sql)?;
        bind(&mut statement, parameters)?;
        let width = statement.column_count();
        let mut found = statement.raw_query();
        let mut rows = Vec::new();
        while let Some(row) = found.next()? {
            let cells: rusqlite::Result<Vec<_>> = (0..width).map(|column| row.get(column)).collect();
            rows.push(Row::of_sqlite(cells?));
        }

        Ok(rows)
    }

    pub(crate) fn execute_all(&mut self, statements: &[Statement<'_>]) -> Result<Vec<u64>> {
        statements.iter().map(|statement| self.execute(&statement.sql, &statement.parameters)).collect()
    }

    pub(crate) fn run_script(&mut self, script: &str) -> Result<()> {
        Ok(self.connection.execute_batch(script)?)
    }

    pub(crate) fn number(&mut self, sql: &str) -> Result<i64> {
        let mut row = self.query(sql, &[])?.pop().ok_or_else(|| StorageError::failed(format!("No result: {sql}")))?;
        row.int()
    }

    pub(crate) fn begin(&mut self) -> Result<()> {
        if self.is_in_transaction() {
            self.roll_back();
        }

        self.execute("BEGIN IMMEDIATE", &[]).map(drop)
    }

    pub(crate) fn commit(&mut self) -> Result<()> {
        self.execute("COMMIT", &[]).map(drop)
    }

    pub(crate) fn roll_back(&mut self) {
        if self.is_in_transaction() {
            let _ = self.execute("ROLLBACK", &[]);
        }
    }

    fn is_in_transaction(&self) -> bool {
        !self.connection.is_autocommit()
    }
}

fn bind(statement: &mut rusqlite::Statement<'_>, parameters: &[Value<'_>]) -> Result<()> {
    for index in 1..=statement.parameter_count() {
        let number = statement
            .parameter_name(index)
            .and_then(|name| name.strip_prefix('$'))
            .and_then(|digits| digits.parse::<usize>().ok());
        let value = number
            .and_then(|number| parameters.get(number.checked_sub(1)?))
            .ok_or_else(|| StorageError::failed("A SQLite statement has a parameter without a value."))?;
        statement.raw_bind_parameter(index, value)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests;
